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

//! The gallery: photos and videos in the home folder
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
use crate::widgets::scrubber::{self, LpScrubber};
use crate::widgets::timeline::LpTimeline;
use crate::util::gettext::*;

/// Tile sizes for the zoom buttons
const TILE_SIZES: [i32; 6] = [64, 96, 136, 184, 248, 320];
/// Space between tiles
const TILE_GAP: i32 = 3;
/// Height of a month's heading in the timeline
const HEADER_HEIGHT: i32 = 52;
/// Width of the posters of films and shows, which are two by three
const POSTER_WIDTH: i32 = 150;
/// Comic covers are larger than film posters, as they are read
const COMIC_WIDTH: i32 = 185;
/// Thumbnails loaded at the same time
fn parallel_thumbnails() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 4))
}

#[derive(Debug, Clone, PartialEq)]
enum Source {
    Library,
    Favorites,
    /// Files added in the last 30 days, newest first
    Recent,
    /// Photos taken on this day in earlier years
    Memories,
    Kind(library::Kind),
    /// Long videos: films
    Movies,
    /// Episodes of series, by show and season
    Shows,
    /// One show's seasons and episodes
    Show(String),
    /// The sidebar row that opens and folds the More group
    More,
    /// Behind a passcode
    Hidden,
    /// The trash, to restore from
    Trash,
    /// Copies and near copies
    Duplicates,
    Videos,
    Screenshots(PathBuf),
    Albums,
    Album(PathBuf),
    /// A camera, phone or memory card
    Device(PathBuf),
    /// The people the photo servers recognised
    People,
    /// The photos of one of them, by `cloud::Person::key`
    Person(String),
    /// Comics and manga, a cover for each series or book
    Comics,
    /// The books of one series, by `comic::Series::id`
    ComicSeries(PathBuf),
    /// All photos of a cloud account, by its folder
    Cloud(PathBuf),
    Map,
    Places,
    /// Photos taken in one square of `cell` degrees
    Area { row: i64, column: i64, cell: f64 },
    /// Photos taken in and around one town
    Place(String),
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
    Month { title: String, count: String, year: i32 },
    /// Photos side by side, and the row's height when laid out justified
    /// for whole photos, 0 for squares; and whether it fills the width
    Tiles(Vec<Item>, i32, bool),
}

/// Width over height of `item` in the library, kept between a tall photo
/// and a wide panorama; square when unknown
fn aspect(item: &Item) -> f64 {
    let ratio = match item.size {
        Some((width, height)) if width > 0 && height > 0 => f64::from(width) / f64::from(height),
        _ if item.video => 16. / 9.,
        _ => 1.,
    };
    ratio.clamp(0.5, 3.)
}

/// `items` in rows that fill `width` exactly, each as close to `target`
/// high as the photos allow, like Google Photos; the last row keeps
/// `target` and does not stretch
fn justify(items: &[Item], width: i32, target: i32) -> Vec<(Vec<Item>, i32, bool)> {
    let height_for = |sum: f64, count: usize| f64::from(width - TILE_GAP * (count as i32 - 1)) / sum;
    let mut rows = Vec::new();
    let mut start = 0;
    while start < items.len() {
        let mut sum = 0.;
        let mut end = start;
        let mut full = false;
        while end < items.len() {
            sum += aspect(&items[end]);
            end += 1;
            let height = height_for(sum, end - start);
            if height <= f64::from(target) {
                full = true;
                // One photo fewer, if that row is nearer the height wanted
                let last = aspect(&items[end - 1]);
                if end - start > 1 {
                    let fewer = height_for(sum - last, end - start - 1);
                    if fewer - f64::from(target) < f64::from(target) - height {
                        end -= 1;
                        sum -= last;
                    }
                }
                break;
            }
        }
        let height = if full { height_for(sum, end - start).round() as i32 } else { target };
        rows.push((items[start..end].to_vec(), height.max(16), full));
        start = end;
    }
    rows
}

/// Year and month of a library date
fn year_month(date: i64) -> (i32, u32) {
    chrono::DateTime::from_timestamp(date, 0)
        .map(|date| (date.year(), date.month()))
        .unwrap_or((1970, 1))
}

/// A month's name in the app's language, not the system's region, so the
/// dates read in the same language as everything else
fn month_name(month: u32) -> String {
    match month {
        1 => gettext("January"),
        2 => gettext("February"),
        3 => gettext("March"),
        4 => gettext("April"),
        5 => gettext("May"),
        6 => gettext("June"),
        7 => gettext("July"),
        8 => gettext("August"),
        9 => gettext("September"),
        10 => gettext("October"),
        11 => gettext("November"),
        _ => gettext("December"),
    }
}

fn month_title(year: i32, month: u32) -> String {
    // Translators: A month and its year, such as "June 2025"
    gettext_f("{} {}", [month_name(month), year.to_string()])
}

/// How many photos and videos there are, as "3 photos, 1 video"
fn count_text<'a>(items: impl IntoIterator<Item = &'a Item>) -> String {
    let (mut photos, mut videos) = (0u32, 0u32);
    for item in items {
        if item.video {
            videos += 1;
        } else {
            photos += 1;
        }
    }
    let photos_text = ngettext("{} photo", "{} photos", photos).replace("{}", &photos.to_string());
    let videos_text = ngettext("{} video", "{} videos", videos).replace("{}", &videos.to_string());
    match (photos, videos) {
        (_, 0) => photos_text,
        (0, _) => videos_text,
        // Translators: Photos and videos, such as "3 photos, 1 video"
        _ => gettext_f("{}, {}", [photos_text, videos_text]),
    }
}

/// Start of the text dragged with selected photos
const ITEMS_PREFIX: &str = "blick-items:\n";

/// Called with the path of a clicked photo or video, and the list it is in
/// and whether the folder strip shows
type OpenCallback = Box<dyn Fn(&Path, &[PathBuf], bool)>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct LpGallery {
        pub(super) items: RefCell<Rc<Vec<Item>>>,
        pub(super) source: RefCell<Option<Source>>,
        pub(super) view: Cell<Option<View>>,
        /// The view chosen on each page, so Years in the Library does not
        /// turn Videos into one big card
        pub(super) views: RefCell<HashMap<String, View>>,
        /// Set while the switcher is moved to a page's own view
        pub(super) restoring_view: Cell<bool>,
        /// Status page for a page with nothing to show
        pub(super) nothing: adw::StatusPage,
        pub(super) zoom: Cell<usize>,
        pub(super) columns: Cell<usize>,
        /// Tile size, so a row fills the width
        pub(super) tile_px: Cell<i32>,
        /// The width the justified rows were laid out for
        justified_width: Cell<i32>,
        pub(super) scanning: Cell<bool>,
        pub(super) rescan_pending: Cell<bool>,

        pub(super) split: adw::OverlaySplitView,
        /// The grid, or a photo or video opened from it
        pub(super) pages: gtk::Stack,
        pub(super) viewer: crate::widgets::LpShrinkBin,
        pub(super) swipe_animation: RefCell<Option<adw::TimedAnimation>>,
        pub(super) swipe_pointer: Cell<Option<(f64, f64)>>,
        pub(super) swipe_header_opacity: Cell<Option<f64>>,
        /// The sidebar's own menu, for the grid
        pub(super) grid_menu: RefCell<Option<gio::Menu>>,
        /// The viewer whose menu the sidebar shows while it is open here,
        /// so there is one menu instead of two
        pub(super) borrowed_menu: RefCell<Option<(crate::widgets::LpImageWindow, gtk::Popover)>>,
        /// Opens the viewer's menu from the sidebar, in place of `menu_button`
        pub(super) viewer_menu_button: gtk::Button,
        pub(super) sidebar: gtk::ListBox,
        pub(super) sources: RefCell<Vec<Source>>,
        /// Group headings of the sidebar, by row: a line, and a title for
        /// some groups
        pub(super) sidebar_headers: RefCell<HashMap<usize, Option<String>>>,
        /// Row where the folded More group starts
        pub(super) more_index: Cell<usize>,
        pub(super) switcher: adw::ToggleGroup,
        pub(super) stack: gtk::Stack,
        pub(super) years: gtk::FlowBox,
        /// Each year's heading and its months' cards
        pub(super) months_box: gtk::Box,
        /// The timeline's rows
        pub(super) rows: RefCell<Rc<Vec<Row>>>,
        pub(super) list: RefCell<Option<LpTimeline>>,
        pub(super) scrubber: LpScrubber,

        pub(super) albums: gtk::FlowBox,
        pub(super) title_stack: gtk::Stack,
        pub(super) page_title: gtk::Label,
        pub(super) zoom_box: gtk::Box,
        pub(super) new_album_button: gtk::Button,
        pub(super) import_button: gtk::Button,
        /// On the Duplicates page: selects every copy but the best
        pub(super) select_copies_button: gtk::Button,
        /// Bumped by each scan, so only the newest idle thumbnail run goes on
        pub(super) warm_generation: Cell<u32>,
        pub(super) add_photos_button: gtk::Button,
        pub(super) search_bar: gtk::SearchBar,
        pub(super) search: gtk::SearchEntry,

        /// Selection, started with a long press or the select button
        pub(super) select_button: gtk::ToggleButton,
        pub(super) search_button: gtk::ToggleButton,
        pub(super) menu_button: gtk::MenuButton,
        pub(super) select_all_button: gtk::Button,
        /// Back to Albums, Places or the Map from what was opened there
        pub(super) back_button: gtk::Button,
        pub(super) back_to: RefCell<Option<Source>>,
        pub(super) actions: RefCell<Option<gio::SimpleActionGroup>>,
        pub(super) sort_button: RefCell<Option<gtk::MenuButton>>,
        pub(super) shown_cache: RefCell<Option<Rc<Vec<Item>>>>,
        pub(super) scroll_waiters: RefCell<Vec<async_channel::Sender<()>>>,
        pub(super) pinch_base: Cell<f64>,
        /// The pinch scale at which a pinch past the largest thumbnails
        /// opened a photo, which grows out of its thumbnail as it goes on
        pub(super) pinch_open: Cell<Option<f64>>,
        /// While a pinch goes on, and a moment after: the fingers' small
        /// moves would scroll the grid instead
        pub(super) pinching: Cell<bool>,
        pub(super) pinch_generation: Cell<u32>,
        /// Where the pointer is over the grid, in the grid's coordinates
        pub(super) grid_pointer: Cell<Option<(f64, f64)>>,
        /// The point a zoom keeps in place: the thumbnail under it stays
        /// under it
        pub(super) zoom_anchor: Cell<Option<(f64, f64)>>,
        pub(super) sidebar_before_fullscreen: Cell<Option<bool>>,
        pub(super) sidebar_before_media: Cell<Option<bool>>,
        pub(super) wheel_total: Cell<f64>,
        pub(super) wake_queued: Cell<bool>,
        pub(super) cards_dirty: Cell<bool>,
        /// When each shown item was taken, for the date bubble
        pub(super) dates: RefCell<HashMap<PathBuf, i64>>,
        pub(super) selection: RefCell<HashSet<PathBuf>>,
        pub(super) selection_bar: gtk::Revealer,
        pub(super) selection_title: gtk::Label,
        pub(super) upload_button: gtk::MenuButton,
        /// Cloud photos that are copies of photos here, both ways, for the
        /// library the copies were found in
        pub(super) copies: RefCell<Option<(Rc<Vec<Item>>, Rc<HashMap<PathBuf, PathBuf>>, Rc<HashMap<PathBuf, PathBuf>>)>>,
        /// Dragging after a long press selects what the pointer passes
        pub(super) drag_selecting: Cell<bool>,

        pub(super) device_items: RefCell<HashMap<PathBuf, Vec<Item>>>,
        pub(super) favorites: RefCell<HashSet<PathBuf>>,
        pub(super) archived: RefCell<HashSet<PathBuf>>,
        pub(super) hidden: RefCell<HashSet<PathBuf>>,
        pub(super) hidden_unlocked: Cell<bool>,
        pub(super) trash: RefCell<Vec<library::Trashed>>,
        pub(super) duplicates: RefCell<Vec<Vec<Item>>>,
        /// Town each photo with a location was taken in
        pub(super) place_names: RefCell<HashMap<PathBuf, String>>,
        pub(super) bar_stack: gtk::Stack,

        /// Made when the map is first shown
        pub(super) map: RefCell<Option<(shumate::SimpleMap, shumate::MarkerLayer)>>,
        pub(super) map_zoom: Cell<i32>,
        pub(super) places: gtk::FlowBox,
        /// Films or shows as posters
        pub(super) posters: gtk::FlowBox,
        /// A show's seasons and episodes
        pub(super) seasons: gtk::DropDown,
        /// A show's poster, name, count and play buttons
        pub(super) show_header: gtk::Box,
        /// People the servers know, and the photos each is in
        pub(super) people: RefCell<Vec<crate::cloud::Person>>,
        /// Whether the servers were asked for them, and which ask is the last
        pub(super) people_known: Cell<bool>,
        pub(super) people_asked: Cell<Option<u32>>,
        /// Counts the changes to the accounts, which their photos and people
        /// belong to
        pub(super) accounts_generation: Cell<u32>,
        pub(super) cloud_accounts: RefCell<Vec<crate::cloud::Account>>,
        pub(super) person_photos: RefCell<HashMap<String, HashSet<PathBuf>>>,
        pub(super) people_grid: gtk::FlowBox,
        pub(super) no_people: adw::StatusPage,
        /// Photos the servers found for the search, and for which words
        pub(super) cloud_hits: RefCell<(String, HashSet<PathBuf>)>,
        pub(super) cloud_searching: Cell<bool>,
        pub(super) search_generation: Cell<u32>,
        /// A comic series' cover, name, count and read buttons
        pub(super) comic_header: gtk::Box,
        /// The books of the series
        pub(super) comic_books: gtk::ListBox,
        /// Comics: the books last read, one after another, then all of them
        pub(super) comics_hero: adw::Carousel,
        pub(super) comics_hero_box: gtk::Box,
        pub(super) comics_library: gtk::FlowBox,
        pub(super) comics_sort: gtk::DropDown,
        pub(super) reader: crate::widgets::comic_reader::LpComicReader,
        /// The season's name, beside the drop-down when there are several
        pub(super) season_label: gtk::Label,
        pub(super) episodes: gtk::ListBox,
        pub(super) season_list: RefCell<Vec<u32>>,
        /// The episodes listed, in order
        pub(super) episode_paths: RefCell<Vec<PathBuf>>,
        /// Episode names from the internet, by show
        pub(super) episode_names: RefCell<HashMap<String, HashMap<(u32, u32), String>>>,
        pub(super) volumes: RefCell<Option<gio::VolumeMonitor>>,
        /// iPhones whose whole storage was asked to be opened, for DCIM
        pub(super) afc_opened: RefCell<HashSet<String>>,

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
            self.zoom.set(2);
            self.favorites.replace(library::favorites());
            self.archived.replace(library::marked("archive"));
            self.hidden.replace(library::marked("hidden"));
            self.build();
            // Ready to play a video soon after the gallery shows
            glib::timeout_add_local_once(std::time::Duration::from_secs(2), || {
                crate::widgets::video_player::warm_up();
            });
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
                    if source == Some(Source::More) {
                        let open = settings().boolean("sidebar-more-open");
                        let _ = settings().set_boolean("sidebar-more-open", !open);
                        let index = row.index();
                        imp.fill_sidebar();
                        // The rows are new: focus stays on More, so the keys
                        // go on into the group
                        if let Some(row) = imp.sidebar.row_at_index(index) {
                            row.grab_focus();
                        }
                        return;
                    }
                    if let Some(source) = source {
                        // Any row, the chosen one too, leaves an open photo
                        if imp.pages.visible_child_name().as_deref() == Some("viewer") {
                            let _ = obj.activate_action("win.show-gallery", None);
                        }
                        obj.show_grid();
                        imp.show_source(source);
                        // GTK selected the row before the source changed,
                        // and the selection handler put it back
                        imp.sidebar.select_row(Some(row));
                        // A sidebar over a narrow window gets out of the way
                        if imp.split.is_collapsed() {
                            imp.split.set_show_sidebar(false);
                        }
                    }
                }
            ));
            self.sidebar.connect_row_selected(glib::clone!(
                #[weak]
                obj,
                move |sidebar, row| {
                    let imp = obj.imp();
                    // Moving with the keys moves the highlight too; it goes
                    // back to the shown entry when focus leaves
                    if sidebar.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN) {
                        return;
                    }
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
            let focus = gtk::EventControllerFocus::new();
            focus.connect_leave(glib::clone!(
                #[weak]
                obj,
                move |_| {
                    let imp = obj.imp();
                    let current = imp.source.borrow().clone();
                    let index = imp.sources.borrow().iter().position(|source| Some(source) == current.as_ref());
                    if let Some(row) = index.and_then(|index| imp.sidebar.row_at_index(index as i32)) {
                        imp.sidebar.select_row(Some(&row));
                    }
                }
            ));
            self.sidebar.add_controller(focus);
            // An album dropped on the sidebar is pinned there
            let drop = gtk::DropTarget::new(String::static_type(), gdk::DragAction::COPY);
            drop.connect_drop(glib::clone!(
                #[weak]
                obj,
                #[upgrade_or]
                false,
                move |_, value, _, y| {
                    let Ok(text) = value.get::<String>() else {
                        return false;
                    };
                    let imp = obj.imp();
                    // Photos dropped on an album go into it
                    if text.starts_with(ITEMS_PREFIX) {
                        let source = imp
                            .sidebar
                            .row_at_y(y as i32)
                            .and_then(|row| imp.sources.borrow().get(row.index() as usize).cloned());
                        if let Some(Source::Album(album)) = source {
                            imp.move_selection(album);
                            return true;
                        }
                        return false;
                    }
                    imp.pin(&text, true);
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

            // The list only shows headings its header function sets: each
            // group's name, with space above it; More opens and closes
            self.sidebar.set_header_func(glib::clone!(
                #[weak]
                obj,
                move |row, _| {
                    let imp = obj.imp();
                    let index = row.index() as usize;
                    let entry = imp.sidebar_headers.borrow().get(&index).cloned();
                    let Some(title) = entry else {
                        row.set_header(None::<&gtk::Widget>);
                        return;
                    };
                    let Some(title) = title else {
                        // Only space, before the More row
                        let space = gtk::Box::new(gtk::Orientation::Vertical, 0);
                        space.set_size_request(-1, 10);
                        row.set_header(Some(&space));
                        return;
                    };
                    let label = gtk::Label::new(Some(&title));
                    label.add_css_class("heading");
                    label.add_css_class("dimmed");
                    label.set_halign(gtk::Align::Start);
                    label.set_hexpand(true);
                    let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                    header.add_css_class("sidebar-heading");
                    header.set_margin_start(12);
                    header.set_margin_end(12);
                    header.set_margin_top(if index == 0 { 4 } else { 14 });
                    header.set_margin_bottom(4);
                    header.append(&label);
                    if index == imp.more_index.get() {
                        let open = settings().boolean("sidebar-more-open");
                        let arrow = gtk::Image::from_icon_name(if open {
                            "glance-chevron-down-symbolic"
                        } else {
                            "glance-right-symbolic"
                        });
                        arrow.add_css_class("dimmed");
                        header.append(&arrow);
                        let click = gtk::GestureClick::new();
                        click.connect_released(glib::clone!(
                            #[weak]
                            obj,
                            move |_, _, _, _| {
                                let open = settings().boolean("sidebar-more-open");
                                let _ = settings().set_boolean("sidebar-more-open", !open);
                                obj.imp().fill_sidebar();
                            }
                        ));
                        header.add_controller(click);
                        header.set_cursor_from_name(Some("pointer"));
                        header.set_tooltip_text(Some(&if open { gettext("Fold") } else { gettext("Show More") }));
                    }
                    row.set_header(Some(&header));
                }
            ));

            let sidebar_scroll = gtk::ScrolledWindow::new();
            sidebar_scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
            sidebar_scroll.set_child(Some(&self.sidebar));
            let sidebar_header = adw::HeaderBar::new();
            sidebar_header.pack_start(&self.search_button);
            sidebar_header.pack_end(&self.menu_button);
            sidebar_header.pack_end(&self.viewer_menu_button);
            self.viewer_menu_button.set_icon_name("glance-more-symbolic");
            self.viewer_menu_button.set_tooltip_text(Some(&gettext("Main Menu")));
            self.viewer_menu_button.set_visible(false);
            self.viewer_menu_button.connect_clicked(glib::clone!(
                #[weak]
                obj,
                move |button| {
                    let imp = obj.imp();
                    let borrowed = imp.borrowed_menu.borrow().clone();
                    if let Some((viewer, popover)) = borrowed
                        && let Some(bounds) = button.compute_bounds(&viewer)
                    {
                        popover.set_pointing_to(Some(&gdk::Rectangle::new(
                            bounds.x() as i32,
                            bounds.y() as i32,
                            bounds.width() as i32,
                            bounds.height() as i32,
                        )));
                        popover.popup();
                    }
                }
            ));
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
                    let imp = obj.imp();
                    imp.view.set(Some(view));
                    if !imp.restoring_view.get() {
                        let key = format!("{:?}", imp.source.borrow().clone().unwrap_or(Source::Library));
                        imp.views.borrow_mut().insert(key, view);
                    }
                    imp.show_view();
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
            let menu_button = &self.menu_button;
            menu_button.set_icon_name("glance-more-symbolic");
            menu_button.set_menu_model(Some(&menu));
            self.grid_menu.replace(Some(menu));
            menu_button.set_primary(true);
            self.pages.connect_visible_child_name_notify(glib::clone!(
                #[weak]
                obj,
                move |_| obj.imp().sync_menu()
            ));
            menu_button.set_tooltip_text(Some(&gettext("Main Menu")));

            let sidebar_toggle = gtk::ToggleButton::new();
            sidebar_toggle.set_icon_name("glance-sidebar-symbolic");
            sidebar_toggle.set_tooltip_text(Some(&gettext("Show Sidebar")));

            let sort_section = gio::Menu::new();
            sort_section.append(Some(&gettext("_Newest First")), Some("gallery.sort::newest"));
            sort_section.append(Some(&gettext("_Oldest First")), Some("gallery.sort::oldest"));
            sort_section.append(Some(&gettext("_Name (A–Z)")), Some("gallery.sort::name"));
            sort_section.append(Some(&gettext("_Size (Largest First)")), Some("gallery.sort::size"));
            sort_section.append(Some(&gettext("_Type")), Some("gallery.sort::type"));
            let view_section = gio::Menu::new();
            view_section.append(Some(&gettext("Show _Whole Photos")), Some("gallery.library-whole-photos"));
            sort_section.append_section(None, &view_section);
            let sort_button = gtk::MenuButton::new();
            sort_button.set_icon_name("glance-sort-symbolic");
            sort_button.set_tooltip_text(Some(&gettext("Sort")));
            sort_button.set_create_popup_func(glib::clone!(
                #[weak]
                obj,
                #[strong]
                sort_section,
                move |button| {
                    // Albums sort their own way
                    let albums = obj.imp().source.borrow().as_ref() == Some(&Source::Albums);
                    if albums {
                        let menu = gio::Menu::new();
                        menu.append(Some(&gettext("_Name")), Some("gallery.album-sort::name"));
                        menu.append(Some(&gettext("_Newest Photo")), Some("gallery.album-sort::newest"));
                        menu.append(Some(&gettext("_Most Items")), Some("gallery.album-sort::count"));
                        button.set_menu_model(Some(&menu));
                    } else {
                        button.set_menu_model(Some(&sort_section));
                    }
                }
            ));
            self.sort_button.replace(Some(sort_button.clone()));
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
            self.search.set_hexpand(true);
            self.search.set_max_width_chars(40);
            self.search.set_placeholder_text(Some(&gettext("Search names, albums and dates")));
            self.search.connect_search_changed(glib::clone!(
                #[weak]
                obj,
                move |_| {
                    let imp = obj.imp();
                    imp.ask_servers();
                    imp.refresh();
                }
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
            self.import_button.set_child(Some(&{
                let content = adw::ButtonContent::new();
                content.set_icon_name("glance-import-symbolic");
                content.set_label(&gettext("_Import"));
                content.set_use_underline(true);
                content
            }));
            self.import_button.set_action_name(Some("gallery.import"));
            self.select_copies_button.set_label(&gettext("Select Extra Copies"));
            self.select_copies_button
                .set_tooltip_text(Some(&gettext("Keeps the best copy of each and selects the rest")));
            self.select_copies_button.set_visible(false);
            self.select_copies_button.connect_clicked(glib::clone!(
                #[weak]
                obj,
                move |_| obj.imp().select_extra_copies()
            ));
            self.import_button.add_css_class("suggested-action");
            self.import_button.set_visible(false);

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

            self.back_button.set_icon_name("glance-back-symbolic");
            self.back_button.set_tooltip_text(Some(&gettext("Back")));
            self.back_button.set_visible(false);
            self.back_button.connect_clicked(glib::clone!(
                #[weak]
                obj,
                move |_| {
                    let back = obj.imp().back_to.take();
                    if let Some(back) = back {
                        obj.imp().show_source(back);
                    }
                }
            ));

            // The mouse's back button and Alt+Left go back, as in a browser
            let back_click = gtk::GestureClick::new();
            back_click.set_button(8);
            back_click.set_propagation_phase(gtk::PropagationPhase::Capture);
            back_click.connect_pressed(glib::clone!(
                #[weak]
                obj,
                move |gesture, _, _, _| {
                    if obj.imp().go_back() {
                        gesture.set_state(gtk::EventSequenceState::Claimed);
                    }
                }
            ));
            obj.add_controller(back_click);
            let back_keys = gtk::ShortcutController::new();
            back_keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Alt>Left"),
                Some(gtk::CallbackAction::new(glib::clone!(
                    #[weak]
                    obj,
                    #[upgrade_or]
                    glib::Propagation::Proceed,
                    move |_, _| {
                        if obj.imp().go_back() {
                            glib::Propagation::Stop
                        } else {
                            glib::Propagation::Proceed
                        }
                    }
                ))),
            ));
            obj.add_controller(back_keys);

            // A two-finger swipe to the right on the touchpad goes back from
            // an album, show or other page opened from another one. Photos
            // have their own swipes, to the next and previous one.
            let swipe = gtk::EventControllerScroll::new(
                gtk::EventControllerScrollFlags::BOTH_AXES,
            );
            swipe.set_propagation_phase(gtk::PropagationPhase::Capture);
            let swiped = std::rc::Rc::new(std::cell::Cell::new(0f64));
            swipe.connect_scroll_begin({
                let swiped = swiped.clone();
                move |_| swiped.set(0.)
            });
            swipe.connect_scroll(glib::clone!(
                #[weak]
                obj,
                #[strong]
                swiped,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |controller, dx, dy| {
                    let imp = obj.imp();
                    let on_page = imp.back_button.is_visible()
                        && imp.pages.visible_child_name().as_deref() == Some("grid");
                    if !on_page
                        || controller.unit() != gdk::ScrollUnit::Surface
                        || dx.abs() <= dy.abs()
                    {
                        return glib::Propagation::Proceed;
                    }
                    let total = swiped.get() + finger_sign(controller) * dx;
                    swiped.set(total);
                    if total > 120. {
                        swiped.set(f64::NEG_INFINITY);
                        imp.go_back();
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                }
            ));
            obj.add_controller(swipe);

            let header = adw::HeaderBar::new();
            header.pack_start(&self.back_button);
            header.pack_start(&sidebar_toggle);
            header.pack_start(&self.zoom_box);
            header.pack_start(&self.select_all_button);
            header.set_title_widget(Some(&self.title_stack));
            header.pack_end(&self.select_button);
            header.pack_end(&sort_button);

            header.pack_end(&self.new_album_button);
            header.pack_end(&self.import_button);
            header.pack_end(&self.select_copies_button);
            self.add_photos_button.set_icon_name("glance-add-symbolic");
            self.add_photos_button.set_tooltip_text(Some(&gettext("Add Photos")));
            self.add_photos_button.set_action_name(Some("gallery.add-to-album"));
            self.add_photos_button.set_visible(false);
            header.pack_end(&self.add_photos_button);

            // Years and months as cards
            setup_card_flow(&self.years);
            self.years.set_margin_top(18);
            self.months_box.set_orientation(gtk::Orientation::Vertical);
            self.months_box.set_valign(gtk::Align::Start);
            self.months_box.set_margin_bottom(18);
            let years_scroll = gtk::ScrolledWindow::new();
            years_scroll.set_child(Some(&self.years));
            let months_scroll = gtk::ScrolledWindow::new();
            months_scroll.set_child(Some(&self.months_box));
            for scroll in [&years_scroll, &months_scroll] {
                scroll.vadjustment().connect_value_changed(glib::clone!(
                    #[weak]
                    obj,
                    move |_| obj.imp().wake_scroll_waiters()
                ));
            }

            // All photos: month titles and rows of tiles, every row's height
            // known so scrolling is steady
            let timeline = LpTimeline::default();
            timeline.add_css_class("gallery-list");
            let all_scroll = gtk::ScrolledWindow::new();
            all_scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
            // The scrubber takes the scroll bar's place
            all_scroll.set_vscrollbar_policy(gtk::PolicyType::External);
            all_scroll.set_child(Some(&timeline));
            all_scroll.set_hexpand(true);
            self.list.replace(Some(timeline.clone()));
            timeline.connect_width_changed(glib::clone!(
                #[weak]
                obj,
                move || {
                    glib::idle_add_local_once(glib::clone!(
                        #[weak]
                        obj,
                        move || obj.imp().relayout()
                    ));
                }
            ));
            all_scroll.vadjustment().connect_value_changed(glib::clone!(
                #[weak]
                obj,
                move |_| {
                    obj.imp().update_scrubber_view();
                    obj.imp().wake_scroll_waiters();
                }
            ));
            all_scroll.vadjustment().connect_page_size_notify(glib::clone!(
                #[weak]
                obj,
                move |_| obj.imp().update_scrubber_view()
            ));
            self.scrubber.connect_jump(glib::clone!(
                #[weak]
                all_scroll,
                move |place| all_scroll.vadjustment().set_value(place)
            ));
            // The scrubber in its own column beside the grid, as in Verso,
            // so it never covers the photos. The grid runs under the whole header and keeps a margin
            // for the scrubber, so the header's edge spans the window
            // minus most of the grid's own edge margin, so the years sit close
            timeline.set_margin_end(scrubber::WIDTH - 8);
            let all = gtk::Overlay::new();
            all.set_child(Some(&all_scroll));
            self.scrubber.add_css_class("gallery-scrubber");
            self.scrubber.set_halign(gtk::Align::End);
            all.add_overlay(&self.scrubber);

            let empty = adw::StatusPage::new();
            empty.set_icon_name(Some("glance-library-symbolic"));
            empty.set_title(&gettext("No Photos"));
            empty.set_description(Some(&gettext(
                "Photos and videos in your home folder show here",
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

            // People: a face and a name for each
            self.people_grid.set_selection_mode(gtk::SelectionMode::None);
            self.people_grid.set_homogeneous(true);
            self.people_grid.set_valign(gtk::Align::Start);
            self.people_grid.set_column_spacing(12);
            self.people_grid.set_row_spacing(18);
            self.people_grid.set_margin_top(18);
            self.people_grid.set_margin_bottom(18);
            self.people_grid.set_margin_start(18);
            self.people_grid.set_margin_end(18);
            self.people_grid.set_max_children_per_line(12);
            let people_scroll = gtk::ScrolledWindow::new();
            people_scroll.set_child(Some(&self.people_grid));
            self.stack.add_named(&people_scroll, Some("people"));
            self.no_people.set_icon_name(Some("glance-people-symbolic"));
            self.no_people.set_title(&gettext("No People Yet"));
            self.no_people.set_description(Some(&gettext(
                "Name people in Immich or PhotoPrism, and they show here with their photos",
            )));
            self.stack.add_named(&self.no_people, Some("no-people"));

            // Films and shows: posters of one shape, the name under each
            // Even, tight gaps: the cells are as wide as the posters
            self.posters.set_selection_mode(gtk::SelectionMode::None);
            self.posters.set_homogeneous(false);
            self.posters.set_valign(gtk::Align::Start);
            self.posters.set_halign(gtk::Align::Start);
            self.posters.set_column_spacing(14);
            self.posters.set_row_spacing(18);
            self.posters.set_margin_top(18);
            self.posters.set_margin_bottom(18);
            self.posters.set_margin_start(18);
            self.posters.set_margin_end(18);
            self.posters.set_max_children_per_line(12);
            let posters_scroll = gtk::ScrolledWindow::new();
            posters_scroll.set_child(Some(&self.posters));
            self.stack.add_named(&posters_scroll, Some("posters"));

            // A show: its seasons in a drop-down, the season's episodes below
            self.seasons.set_halign(gtk::Align::End);
            self.seasons.set_valign(gtk::Align::Center);
            self.seasons.connect_selected_notify(glib::clone!(
                #[weak]
                obj,
                move |_| obj.imp().fill_episodes()
            ));
            self.episodes.add_css_class("boxed-list");
            self.episodes.set_selection_mode(gtk::SelectionMode::None);
            self.episodes.connect_row_activated(glib::clone!(
                #[weak]
                obj,
                move |_, row| {
                    let imp = obj.imp();
                    let list = imp.episode_paths.borrow().clone();
                    if let Some(path) = list.get(row.index() as usize) {
                        imp.open_video(path, &list);
                    }
                }
            ));
            let show_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
            show_box.set_margin_top(18);
            show_box.set_margin_bottom(18);
            show_box.set_margin_start(18);
            show_box.set_margin_end(18);
            self.show_header.set_spacing(18);
            self.show_header.set_margin_bottom(12);
            show_box.append(&self.show_header);
            self.season_label.add_css_class("title-4");
            self.season_label.set_halign(gtk::Align::Start);
            self.season_label.set_hexpand(true);
            let season_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            season_row.append(&self.season_label);
            season_row.append(&self.seasons);
            show_box.append(&season_row);
            show_box.append(&self.episodes);
            let show_clamp = adw::Clamp::new();
            show_clamp.set_maximum_size(900);
            show_clamp.set_child(Some(&show_box));
            let show_scroll = gtk::ScrolledWindow::new();
            show_scroll.set_child(Some(&show_clamp));
            show_scroll.vadjustment().connect_value_changed(glib::clone!(
                #[weak]
                obj,
                move |_| obj.imp().wake_scroll_waiters()
            ));
            self.stack.add_named(&show_scroll, Some("show"));

            // Comics: the books last read, one after another, then all of them
            self.comics_hero.set_spacing(24);
            self.comics_hero.set_allow_scroll_wheel(false);
            let dots = adw::CarouselIndicatorDots::new();
            dots.set_carousel(Some(&self.comics_hero));
            let section = &self.comics_hero_box;
            section.set_orientation(gtk::Orientation::Vertical);
            section.set_spacing(6);
            section.set_margin_bottom(12);
            section.append(&self.comics_hero);
            section.append(&dots);
            // Turns to the next book now and then
            glib::timeout_add_seconds_local(8, glib::clone!(
                #[weak(rename_to = carousel)]
                self.comics_hero,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    let count = carousel.n_pages();
                    // Not under the pointer, nor with the focus on its button
                    let used = carousel.state_flags().contains(gtk::StateFlags::PRELIGHT) || carousel.focus_child().is_some();
                    if count > 1 && carousel.is_mapped() && !used {
                        let next = (carousel.position().round() as u32 + 1) % count;
                        carousel.scroll_to(&carousel.nth_page(next), true);
                    }
                    glib::ControlFlow::Continue
                }
            ));
            let library_title = gtk::Label::new(Some(&gettext("Library")));
            library_title.add_css_class("title-4");
            library_title.set_halign(gtk::Align::Start);
            library_title.set_hexpand(true);
            let sorts = gtk::StringList::new(&[&gettext("Recently Read"), &gettext("Title"), &gettext("Recently Added")]);
            self.comics_sort.set_model(Some(&sorts));
            self.comics_sort.set_valign(gtk::Align::Center);
            self.comics_sort.set_tooltip_text(Some(&gettext("Sort")));
            let keys = ["recent", "title", "added"];
            let current = settings().string("comics-sort");
            self.comics_sort.set_selected(keys.iter().position(|key| *key == current.as_str()).unwrap_or(0) as u32);
            self.comics_sort.connect_selected_notify(glib::clone!(
                #[weak]
                obj,
                move |sort| {
                    let key = ["recent", "title", "added"].get(sort.selected() as usize).copied().unwrap_or("recent");
                    let _ = settings().set_string("comics-sort", key);
                    obj.imp().fill_comics();
                }
            ));
            let library_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            library_row.append(&library_title);
            library_row.append(&self.comics_sort);
            let library = &self.comics_library;
            library.set_selection_mode(gtk::SelectionMode::None);
            library.set_homogeneous(true);
            library.set_valign(gtk::Align::Start);
            library.set_column_spacing(12);
            library.set_row_spacing(12);
            library.set_max_children_per_line(12);
            library.set_min_children_per_line(2);
            let comics_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
            comics_box.set_margin_top(12);
            comics_box.set_margin_bottom(24);
            comics_box.set_margin_start(24);
            comics_box.set_margin_end(24);
            comics_box.append(section);
            comics_box.append(&library_row);
            comics_box.append(library);
            let comics_scroll = gtk::ScrolledWindow::new();
            comics_scroll.set_child(Some(&comics_box));
            self.wake_with(&comics_scroll);
            self.stack.add_named(&comics_scroll, Some("comics"));

            // A comic series: its cover and buttons, then each book
            self.comic_books.set_selection_mode(gtk::SelectionMode::None);
            self.comic_books.add_css_class("boxed-list");
            self.comic_books.set_valign(gtk::Align::Start);
            let series_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
            series_box.set_margin_top(18);
            series_box.set_margin_bottom(18);
            series_box.set_margin_start(18);
            series_box.set_margin_end(18);
            self.comic_header.set_spacing(24);
            series_box.append(&self.comic_header);
            let series_clamp = adw::Clamp::new();
            series_clamp.set_maximum_size(1100);
            series_clamp.set_child(Some(&series_box));
            let series_scroll = gtk::ScrolledWindow::new();
            series_scroll.set_child(Some(&series_clamp));
            self.wake_with(&series_scroll);
            self.stack.add_named(&series_scroll, Some("comic-series"));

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
            timeline.add_controller(drag_select);

            let no_location = adw::StatusPage::new();
            no_location.set_icon_name(Some("glance-map-symbolic"));
            no_location.set_title(&gettext("No Photos With a Location"));
            no_location.set_description(Some(&gettext(
                "Photos taken with location turned on show here",
            )));
            self.stack.add_named(&no_location, Some("no-location"));

            // An empty album, with a way to fill it
            let empty_album = adw::StatusPage::new();
            empty_album.set_icon_name(Some("glance-albums-symbolic"));
            empty_album.set_title(&gettext("Album Is Empty"));
            empty_album.set_description(Some(&gettext(
                "Add photos and videos from your computer, or select them in the library and choose Add to Album",
            )));
            let add_photos = gtk::Button::with_mnemonic(&gettext("_Add Photos…"));
            add_photos.add_css_class("pill");
            add_photos.add_css_class("suggested-action");
            add_photos.set_halign(gtk::Align::Center);
            add_photos.set_action_name(Some("gallery.add-to-album"));
            empty_album.set_child(Some(&add_photos));
            self.stack.add_named(&empty_album, Some("empty-album"));

            // Any other page with nothing in it says so
            self.stack.add_named(&self.nothing, Some("nothing"));
            self.stack.add_named(&loading, Some("loading"));
            self.stack.add_named(&empty, Some("empty"));
            self.stack.add_named(&years_scroll, Some("years"));
            self.stack.add_named(&months_scroll, Some("months"));
            self.stack.add_named(&all, Some("all"));
            // Pages switch at once, which feels quickest
            self.stack.set_transition_type(gtk::StackTransitionType::None);
            self.stack.connect_visible_child_notify(glib::clone!(
                #[weak]
                obj,
                move |_| obj.imp().wake_scroll_waiters()
            ));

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
            // Sends the selection to a cloud account
            let upload = &self.upload_button;
            upload.set_child(Some(&labelled("glance-cloud-symbolic", &gettext("_Upload"))));
            upload.set_direction(gtk::ArrowType::Up);
            upload.add_css_class("flat");
            upload.set_create_popup_func(|button| {
                let menu = gio::Menu::new();
                for account in crate::cloud::upload_accounts() {
                    let item = gio::MenuItem::new(
                        Some(&account.label()),
                        Some(&gio::Action::print_detailed_name("gallery.upload", Some(&account.id.to_variant()))),
                    );
                    menu.append_item(&item);
                }
                button.set_menu_model(Some(&menu));
            });
            let start = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            start.append(&move_to);
            start.append(upload);
            let trash = gtk::Button::new();
            trash.set_child(Some(&labelled("glance-trash-symbolic", &gettext("_Delete"))));
            trash.set_action_name(Some("gallery.trash"));
            trash.add_css_class("flat");
            trash.add_css_class("error");
            let favorite = gtk::Button::new();
            favorite.set_child(Some(&labelled("glance-heart-symbolic", &gettext("_Favorite"))));
            favorite.set_action_name(Some("gallery.favorite"));
            favorite.add_css_class("flat");
            selection_box.set_start_widget(Some(&start));
            selection_box.set_center_widget(Some(&favorite));
            selection_box.set_end_widget(Some(&trash));

            // In Recently Deleted: put back, or delete for good
            let trash_box = gtk::CenterBox::new();
            trash_box.add_css_class("toolbar");
            let restore = gtk::Button::new();
            restore.set_child(Some(&labelled("glance-unarchive-symbolic", &gettext("_Restore"))));
            restore.set_action_name(Some("gallery.restore"));
            restore.add_css_class("flat");
            let forever = gtk::Button::new();
            forever.set_child(Some(&labelled("glance-trash-symbolic", &gettext("Delete _Permanently"))));
            forever.set_action_name(Some("gallery.delete-forever"));
            forever.add_css_class("flat");
            forever.add_css_class("error");
            trash_box.set_start_widget(Some(&restore));
            trash_box.set_end_widget(Some(&forever));

            self.bar_stack.add_named(&selection_box, Some("normal"));
            self.bar_stack.add_named(&trash_box, Some("trash"));
            self.selection_bar.set_child(Some(&self.bar_stack));
            self.selection_bar.set_transition_type(gtk::RevealerTransitionType::SlideUp);

            let content = adw::ToolbarView::new();
            content.add_top_bar(&header);
            content.add_top_bar(&self.search_bar);
            content.set_content(Some(&self.stack));
            content.add_bottom_bar(&self.selection_bar);
            // Typing searches in the grid, not over an open photo
            self.search_bar.set_key_capture_widget(Some(&content));

            // Larger or smaller thumbnails: a pinch on the touchpad, Ctrl and
            // the mouse wheel, or Ctrl and plus or minus
            let pinch = gtk::GestureZoom::new();
            pinch.connect_begin(glib::clone!(
                #[weak]
                obj,
                move |_, _| {
                    let imp = obj.imp();
                    imp.pinch_base.set(1.);
                    imp.pinching.set(true);
                    imp.pinch_generation.set(imp.pinch_generation.get() + 1);
                    // A scroll still gliding stops
                    if let Some(scrolled) = imp
                        .list
                        .borrow()
                        .as_ref()
                        .and_then(|list| list.parent())
                        .and_downcast::<gtk::ScrolledWindow>()
                    {
                        scrolled.set_kinetic_scrolling(false);
                        scrolled.set_kinetic_scrolling(true);
                    }
                }
            ));
            pinch.connect_scale_changed(glib::clone!(
                #[weak]
                obj,
                move |gesture, scale| {
                    let imp = obj.imp();
                    let base = imp.pinch_base.get();
                    // Over a photo, the pinch is the photo's own
                    if imp.pinch_open.get().is_none()
                        && imp.pages.visible_child_name().as_deref() == Some("viewer")
                    {
                        return;
                    }
                    // A photo opened: it follows the fingers, growing out of
                    // its thumbnail
                    if imp.pinch_open.get().is_some() {
                        return;
                    }
                    // Pinching out past the largest thumbnails opens the
                    // photo under the fingers, like Apple Photos
                    if scale > base * 1.1 && imp.zoom.get() + 1 >= TILE_SIZES.len() {
                        let tile = gesture.bounding_box_center().and_then(|(x, y)| {
                            let widget = gesture.widget()?;
                            let picked = widget.pick(x, y, gtk::PickFlags::DEFAULT)?;
                            std::iter::successors(Some(picked), |w| w.parent())
                                .find(|w| w.has_css_class("gallery-tile"))
                        });
                        if let Some(tile) = tile
                            && !imp.select_button.is_active()
                        {
                            let path = PathBuf::from(tile.widget_name().as_str());
                            imp.pinch_open.set(Some(scale));
                            imp.open_growing(&tile, &path);
                        }
                        return;
                    }
                    // The thumbnail between the fingers stays between them
                    let anchor = gesture.bounding_box_center().and_then(|(x, y)| {
                        let list = imp.list.borrow().clone()?;
                        let point = imp.pages.compute_point(&list, &graphene::Point::new(x as f32, y as f32))?;
                        Some((f64::from(point.x()), f64::from(point.y())))
                    });
                    if scale > base * 1.25 {
                        imp.pinch_base.set(scale);
                        imp.zoom_anchor.set(anchor);
                        imp.change_zoom(1);
                    } else if scale < base * 0.8 {
                        imp.pinch_base.set(scale);
                        imp.zoom_anchor.set(anchor);
                        imp.change_zoom(-1);
                    }
                }
            ));
            // Let go: the photo opens fully, or goes back into the grid
            let pinch_done = glib::clone!(
                #[weak]
                obj,
                move || {
                    let imp = obj.imp();
                    imp.pinch_open.set(None);
                    // Lifting the fingers may still scroll a little
                    let generation = imp.pinch_generation.get();
                    glib::timeout_add_local_once(
                        std::time::Duration::from_millis(200),
                        glib::clone!(
                            #[weak]
                            obj,
                            move || {
                                let imp = obj.imp();
                                if imp.pinch_generation.get() == generation {
                                    imp.pinching.set(false);
                                }
                            }
                        ),
                    );
                }
            );
            let done = pinch_done.clone();
            pinch.connect_end(move |_, _| done());
            pinch.connect_cancel(move |_, _| pinch_done());
            // On the pages, so it goes on once the photo is in front
            self.pages.add_controller(pinch);

            let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
            wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
            wheel.connect_scroll(glib::clone!(
                #[weak]
                obj,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |controller, _, dy| {
                    // A pinch does not scroll as well
                    if obj.imp().pinching.get() {
                        return glib::Propagation::Stop;
                    }
                    if !controller.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                        return glib::Propagation::Proceed;
                    }
                    // Touchpads scroll in small steps: zoom once a step adds up
                    let imp = obj.imp();
                    let anchor = imp.grid_pointer.get().and_then(|(x, y)| {
                        let list = imp.list.borrow().clone()?;
                        let point = controller.widget()?.compute_point(&list, &graphene::Point::new(x as f32, y as f32))?;
                        Some((f64::from(point.x()), f64::from(point.y())))
                    });
                    imp.zoom_anchor.set(anchor);
                    let total = imp.wheel_total.get() + dy;
                    if total.abs() >= 1. {
                        imp.wheel_total.set(0.);
                        imp.change_zoom(if total < 0. { 1 } else { -1 });
                    } else {
                        imp.wheel_total.set(total);
                    }
                    glib::Propagation::Stop
                }
            ));
            content.add_controller(wheel);
            let pointer = gtk::EventControllerMotion::new();
            pointer.connect_motion(glib::clone!(
                #[weak]
                obj,
                move |_, x, y| obj.imp().grid_pointer.set(Some((x, y)))
            ));
            pointer.connect_leave(glib::clone!(
                #[weak]
                obj,
                move |_| obj.imp().grid_pointer.set(None)
            ));
            content.add_controller(pointer);

            let keys = gtk::ShortcutController::new();
            keys.set_scope(gtk::ShortcutScope::Global);
            for (key, step) in [
                (gdk::Key::plus, 1),
                (gdk::Key::equal, 1),
                (gdk::Key::KP_Add, 1),
                (gdk::Key::minus, -1),
                (gdk::Key::KP_Subtract, -1),
            ] {
                keys.add_shortcut(gtk::Shortcut::new(
                    Some(gtk::KeyvalTrigger::new(key, gdk::ModifierType::CONTROL_MASK)),
                    Some(gtk::CallbackAction::new(glib::clone!(
                        #[weak]
                        obj,
                        #[weak]
                        content,
                        #[upgrade_or]
                        glib::Propagation::Proceed,
                        move |_, _| {
                            // Only while the grid shows; an open photo zooms itself
                            if !content.is_mapped() {
                                return glib::Propagation::Proceed;
                            }
                            obj.imp().change_zoom(step);
                            glib::Propagation::Stop
                        }
                    ))),
                ));
            }
            content.add_controller(keys);

            let split = &self.split;
            split.set_sidebar(Some(&sidebar_view));
            self.pages.add_named(&content, Some("grid"));
            self.pages.add_named(&self.viewer, Some("viewer"));
            self.pages.add_named(&self.reader, Some("reader"));
            self.reader.connect_closed(glib::clone!(
                #[weak]
                obj,
                move || {
                    let imp = obj.imp();
                    imp.pages.set_visible_child_name("grid");
                    if let Some(shown) = imp.sidebar_before_media.take() {
                        imp.split.set_show_sidebar(shown);
                    }
                    imp.refresh();
                    // Keys such as Alt and Left work on from here, and the
                    // page stays where it was scrolled to
                    if imp.back_button.is_visible() {
                        imp.back_button.grab_focus();
                    } else if let Some(row) = imp.sidebar.selected_row() {
                        row.grab_focus();
                    }
                }
            ));
            self.connect_swipe_down();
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

            // Narrow windows show the sidebar on demand, early enough that
            // the grid keeps three columns
            let breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
                adw::BreakpointConditionLengthType::MaxWidth,
                720.,
                adw::LengthUnit::Sp,
            ));
            breakpoint.add_setter(split, "collapsed", Some(&true.to_value()));
            let breakpoint_bin = adw::BreakpointBin::new();
            breakpoint_bin.set_size_request(360, 294);
            breakpoint_bin.add_breakpoint(breakpoint);
            breakpoint_bin.set_child(Some(split));
            obj.set_child(Some(&breakpoint_bin));

            // The rows follow the width, when it changes
            // (after the layout pass, not in the middle of it)
            all_scroll.hadjustment().connect_page_size_notify(glib::clone!(
                #[weak]
                obj,
                move |_| {
                    glib::idle_add_local_once(glib::clone!(
                        #[weak]
                        obj,
                        move || obj.imp().relayout()
                    ));
                }
            ));
            obj.connect_map(|obj| {
                glib::idle_add_local_once(glib::clone!(
                    #[weak]
                    obj,
                    move || obj.imp().relayout()
                ));
            });
        }

        /// Columns and tile size for the list's width
        fn relayout(&self) {
            self.wake_scroll_waiters();
            let list = self.list.borrow().clone();
            let Some(list) = list.filter(|list| list.width() > 0) else {
                return;
            };
            let width = list.width();
            let columns = self.columns_for(width);
            let size = self.tile_px_for(width, columns);
            // Justified rows are laid out again for any new width
            if let Some(justified) = self.justify_width() {
                if columns != self.columns.get() || justified != self.justified_width.get() {
                    self.columns.set(columns);
                    self.tile_px.set(size);
                    self.fill_rows();
                }
                return;
            }
            if columns != self.columns.get() {
                self.columns.set(columns);
                self.tile_px.set(size);
                self.fill_rows();
            } else if size != self.tile_px.get() {
                self.tile_px.set(size);
                resize_tiles(list.upcast_ref(), size);
                list.set_heights(&self.row_heights(&self.rows.borrow()));
                self.update_months();
            }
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

        pub(super) fn change_zoom(&self, step: i32) {
            let old = self.zoom.get();
            let zoom = (old as i32 + step).clamp(0, TILE_SIZES.len() as i32 - 1) as usize;
            if zoom == old {
                return;
            }
            self.zoom.set(zoom);
            let Some(list) = self.list.borrow().clone() else {
                return;
            };
            // The thumbnail under the pointer or fingers stays where it is
            let anchor = self.zoom_anchor.take().and_then(|(x, y)| {
                let picked = list.pick(x, y, gtk::PickFlags::DEFAULT)?;
                let tile = std::iter::successors(Some(picked), |w| w.parent())
                    .find(|w| w.has_css_class("gallery-tile"))?;
                let bounds = tile.compute_bounds(&list)?;
                let fraction = (y as f32 - bounds.y()) / bounds.height().max(1.);
                Some((PathBuf::from(tile.widget_name().as_str()), fraction, y))
            });
            // Otherwise the photo at the top stays in view
            let top = list
                .vadjustment()
                .and_then(|adjustment| list.row_at(adjustment.value()))
                .and_then(|index| match self.rows.borrow().get(index) {
                    Some(Row::Tiles(items, ..)) => items.first().map(|item| item.path.clone()),
                    _ => None,
                });
            // Each thumbnail moves and grows or shrinks from where it was to
            // its place in the new layout, like the iPhone; text keeps its size
            let ratio = TILE_SIZES[zoom] as f64 / TILE_SIZES[old] as f64;
            list.start_zoom(ratio);
            self.columns.set(0);
            self.relayout();
            if let Some((path, fraction, y)) = anchor {
                let index = self
                    .rows
                    .borrow()
                    .iter()
                    .position(|row| matches!(row, Row::Tiles(items, ..) if items.iter().any(|item| item.path == path)));
                if let Some(top) = index.and_then(|index| list.row_top(index)) {
                    let size = match (index.and_then(|index| self.rows.borrow().get(index).cloned()), self.tile_px.get()) {
                        (Some(Row::Tiles(_, height, _)), _) if height > 0 => height,
                        (_, 0) => self.tile_size(),
                        (_, size) => size,
                    };
                    let value = f64::from(top) + f64::from(fraction) * f64::from(size) - y;
                    if let Some(adjustment) = list.vadjustment() {
                        adjustment.set_value(value);
                        // Again once the new height is laid out, as the
                        // grid may only now be tall enough
                        glib::idle_add_local_once(move || adjustment.set_value(value));
                    }
                }
            } else if let Some(top) = &top {
                self.scroll_to_row(|row| matches!(row, Row::Tiles(items, ..) if items.iter().any(|item| &item.path == top)));
            }
            let target = adw::CallbackAnimationTarget::new(glib::clone!(
                #[weak]
                list,
                move |value| list.set_zoom_progress(value)
            ));
            let animation = adw::TimedAnimation::new(&list, 0., 1., 280, target);
            animation.set_easing(adw::Easing::EaseOutCubic);
            animation.play();
        }

        /// The items of the chosen sidebar entry, searched and sorted, kept
        /// until the next refresh
        pub(super) fn shown(&self) -> Rc<Vec<Item>> {
            if let Some(shown) = self.shown_cache.borrow().clone() {
                return shown;
            }
            let shown = Rc::new(self.compute_shown());
            self.shown_cache.replace(Some(shown.clone()));
            shown
        }

        fn compute_shown(&self) -> Vec<Item> {
            let source = self.source.borrow().clone().unwrap_or(Source::Library);
            let items = match &source {
                Source::Device(root) => {
                    Rc::new(self.device_items.borrow().get(root).cloned().unwrap_or_default())
                }
                Source::Trash => Rc::new(self.trash.borrow().iter().map(|x| x.item.clone()).collect()),
                Source::Duplicates => Rc::new(self.duplicates.borrow().concat()),
                _ => self.items.borrow().clone(),
            };
            let query = self.search.text().to_lowercase();
            let favorites = self.favorites.borrow();
            let hidden = self.hidden.borrow();
            let show_videos = settings().boolean("library-videos");
            // Comics only show on their own pages
            let comics_page = matches!(source, Source::Comics | Source::ComicSeries(_));
            let series_books: HashSet<PathBuf> = match &source {
                Source::ComicSeries(id) => self.series(id).map(|series| series.books.into_iter().collect()).unwrap_or_default(),
                _ => HashSet::new(),
            };
            // A photo here and its copy in the cloud show once, as the one
            // here, except on the account's own page
            let (copies, originals) = self.copies();
            let in_cloud_dirs = |item: &Item, dirs: &HashSet<PathBuf>| {
                let path = originals.get(&item.path).unwrap_or(&item.path);
                path.parent().is_some_and(|dir| dirs.contains(dir))
            };
            let mut shown: Vec<Item> = items
                .iter()
                .filter(|item| {
                    let comic = crate::comic::is_comic(&item.path);
                    match &source {
                        Source::Device(_) | Source::Trash => true,
                        _ => comic == comics_page,
                    }
                })
                .filter(|item| {
                    matches!(source, Source::Cloud(_) | Source::Device(_) | Source::Trash)
                        || !copies.contains_key(&item.path)
                })
                .filter(|item| match &source {
                    Source::Comics => true,
                    Source::People => false,
                    Source::Person(key) => {
                        self.person_photos.borrow().get(key).is_some_and(|set| in_cloud_dirs(item, set))
                    }
                    Source::ComicSeries(_) => series_books.contains(&item.path),
                    Source::Device(_) | Source::Trash | Source::Duplicates => true,
                    Source::More => false,
                    Source::Hidden => self.hidden_unlocked.get() && hidden.contains(&item.path),
                    Source::Favorites => favorites.contains(&item.path) && !hidden.contains(&item.path),
                    // Films and episodes have pages of their own
                    Source::Library => {
                        (show_videos || !item.video)
                            && !library::is_movie(item)
                            && library::episode(&item.path).is_none()
                    }
                    Source::Albums => true,
                    Source::Videos => {
                        item.video && !library::is_movie(item) && library::episode(&item.path).is_none()
                    }
                    Source::Movies => library::is_movie(item),
                    Source::Shows => library::episode(&item.path).is_some(),
                    Source::Show(name) => {
                        library::episode(&item.path).is_some_and(|episode| &episode.show == name)
                    }
                    Source::Recent => item.modified > recent_since(),
                    Source::Memories => is_memory(item),
                    Source::Kind(kind) => library::is_kind(item, *kind),
                    Source::Screenshots(dir) | Source::Album(dir) | Source::Cloud(dir) => item.path.starts_with(dir),
                    Source::Map | Source::Places => item.location.is_some(),
                    Source::Area { row, column, cell } => item
                        .location
                        .is_some_and(|location| cell_of(location, *cell) == (*row, *column)),
                    Source::Place(name) => self.place_names.borrow().get(&item.path) == Some(name),
                })
                .filter(|item| {
                    query.is_empty()
                        || matches_search(item, &query)
                        || (self.cloud_hits.borrow().0 == query && in_cloud_dirs(item, &self.cloud_hits.borrow().1))
                })
                .cloned()
                .collect();
            if source == Source::Recent {
                shown.sort_by_key(|item| std::cmp::Reverse(item.modified));
            } else if !matches!(source, Source::Trash | Source::Duplicates) {
                match settings().string("gallery-sort").as_str() {
                    "oldest" => shown.reverse(),
                    "name" => shown.sort_by_cached_key(|item| {
                        glib::FilenameCollationKey::from(file_name(&item.path))
                    }),
                    "size" => shown.sort_by_cached_key(|item| {
                        std::cmp::Reverse(std::fs::metadata(&item.path).map_or(0, |m| m.len()))
                    }),
                    "type" => shown.sort_by_cached_key(|item| {
                        let extension = item
                            .path
                            .extension()
                            .map(|x| x.to_string_lossy().to_lowercase())
                            .unwrap_or_default();
                        (item.video, extension, std::cmp::Reverse(item.date))
                    }),
                    _ => {}
                }
            }
            shown
        }

        pub(super) fn refresh(&self) {
            self.shown_cache.replace(None);
            self.cards_dirty.set(true);
            let source = self.source.borrow().clone().unwrap_or(Source::Library);
            self.new_album_button.set_visible(source == Source::Albums);
            self.import_button.set_visible(matches!(source, Source::Device(_)));
            self.select_copies_button.set_visible(
                source == Source::Duplicates && !self.duplicates.borrow().is_empty(),
            );
            self.add_photos_button.set_visible(matches!(source, Source::Album(_)));
            // A phone or camera still being read keeps its spinner, so it
            // never looks empty for the minute that can take
            if let Source::Device(root) = &source
                && !self.device_items.borrow().contains_key(root)
            {
                self.stack.set_visible_child_name("loading");
                return;
            }
            if source == Source::People {
                self.fill_people();
            } else if source == Source::Comics {
                self.fill_comics();
            } else if matches!(source, Source::ComicSeries(_)) {
                self.fill_comic_series();
            } else if matches!(source, Source::Movies | Source::Shows) {
                self.fill_posters();
            } else if matches!(source, Source::Show(_)) {
                self.fill_show();
            } else if source == Source::Map {
                self.fill_map();
            } else if source == Source::Places {
                self.fill_places();
            } else if source == Source::Albums {
                self.fill_albums();
            } else if self.items.borrow().is_empty() && !matches!(source, Source::Device(_)) {
                self.stack.set_visible_child_name("empty");
                return;
            }
            self.fill_rows();
            self.show_view();
        }

        fn show_view(&self) {
            let source = self.source.borrow().clone().unwrap_or(Source::Library);
            let selecting = self.select_button.is_active();
            self.bar_stack
                .set_visible_child_name(if source == Source::Trash { "trash" } else { "normal" });
            let page = match source {
                Source::Albums => Some(("albums", gettext("Albums"))),
                Source::Map => Some(("map", gettext("Map"))),
                Source::Places => Some(("places", gettext("Places"))),
                Source::Movies => Some(("posters", gettext("Movies"))),
                Source::Shows => Some(("posters", gettext("TV Shows"))),
                Source::Comics => Some(("comics", gettext("Comics"))),
                Source::People => Some(("people", gettext("People"))),
                Source::ComicSeries(_) => Some(("comic-series", self.source_title(&source))),
                Source::Show(ref name) => Some(("show", name.clone())),
                _ => None,
            };
            // Zoom only where there are thumbnails to zoom
            self.zoom_box
                .set_visible(page.is_none() && !selecting && self.view.get() == Some(View::All));
            self.select_all_button.set_visible(page.is_none() && selecting);
            self.select_button.set_visible(page.is_none());
            if let Some(sort) = self.sort_button.borrow().as_ref() {
                sort.set_visible(page.is_none() || source == Source::Albums);
            }
            self.title_stack.set_visible_child_name(if selecting {
                "selection"
            } else if page.is_some() {
                "title"
            } else {
                "switcher"
            });
            if let Some((name, title)) = page {
                self.page_title.set_label(&title);
                if source == Source::People {
                    let searching = !self.search.text().is_empty();
                    if !self.people_known.get() {
                        self.stack.set_visible_child_name("loading");
                    } else if self.people_grid.first_child().is_some() {
                        self.stack.set_visible_child_name(name);
                    } else if searching && !self.people.borrow().is_empty() {
                        self.show_nothing(&source);
                    } else {
                        self.stack.set_visible_child_name("no-people");
                    }
                    return;
                }
                if matches!(source, Source::Comics | Source::ComicSeries(_)) && self.shown().is_empty() {
                    self.show_nothing(&source);
                    return;
                }
                // Without any photo taken with location on, say so
                let empty = matches!(source, Source::Map | Source::Places) && self.shown().is_empty();
                self.stack.set_visible_child_name(if empty { "no-location" } else { name });
                return;
            }
            if self.items.borrow().is_empty() && !matches!(source, Source::Device(_)) {
                return;
            }
            // Their photos are still asked for
            if let Source::Person(key) = &source
                && !self.person_photos.borrow().contains_key(key)
            {
                self.stack.set_visible_child_name("loading");
                return;
            }
            if self.shown().is_empty() {
                self.show_nothing(&source);
                return;
            }
            if self.view.get() != Some(View::All) {
                self.ensure_cards();
            }
            let name = match self.view.get().unwrap_or(View::All) {
                View::Years => "years",
                View::Months => "months",
                View::All => "all",
            };
            self.stack.set_visible_child_name(name);
        }

        /// A page with nothing to show: its own message, its name as the
        /// title, and none of the view controls
        fn show_nothing(&self, source: &Source) {
            let searching = !self.search.text().is_empty();
            // The servers may still find some
            let asked = !matches!(source, Source::People | Source::Comics | Source::ComicSeries(_));
            if searching && asked && self.cloud_searching.get() {
                self.stack.set_visible_child_name("loading");
                return;
            }
            if matches!(source, Source::Album(_)) && !searching {
                self.stack.set_visible_child_name("empty-album");
            } else {
                let (icon, title, description) = if searching {
                    (
                        "glance-search-symbolic",
                        gettext("No Results"),
                        gettext("Try a different word, a place, a date or a name"),
                    )
                } else {
                    match source {
                        Source::Favorites => (
                            "glance-heart-symbolic",
                            gettext("No Favorites Yet"),
                            gettext("Mark a photo or video with the heart to find it here"),
                        ),
                        Source::Trash => (
                            "glance-trash-symbolic",
                            gettext("Recently Deleted Is Empty"),
                            gettext("Photos and videos you delete stay here until the trash is emptied"),
                        ),
                        Source::Videos => (
                            "glance-video-symbolic",
                            gettext("No Videos"),
                            gettext("Videos in your library folders show here"),
                        ),
                        Source::Screenshots(_) => (
                            "glance-screenshots-symbolic",
                            gettext("No Screenshots"),
                            gettext("Screenshots you take show here"),
                        ),
                        Source::Memories => (
                            "glance-calendar-symbolic",
                            gettext("Nothing From This Day"),
                            gettext("Photos taken on this day in earlier years show here"),
                        ),
                        Source::Duplicates => (
                            "glance-duplicates-symbolic",
                            gettext("No Duplicates"),
                            gettext("No photo is in your library twice"),
                        ),
                        Source::Comics | Source::ComicSeries(_) => (
                            "glance-comics-symbolic",
                            gettext("No Comics"),
                            gettext("Comics in your library folders show here: CBZ, CBR, CB7 and CBT files"),
                        ),
                        Source::Person(_) => (
                            "glance-people-symbolic",
                            gettext("No Photos"),
                            gettext("The server found no photos of this person, or did not answer"),
                        ),
                        Source::Hidden => (
                            "glance-hidden-symbolic",
                            gettext("Nothing Hidden"),
                            gettext("Photos you hide show only here"),
                        ),
                        _ => (
                            "glance-library-symbolic",
                            gettext("Nothing Here"),
                            gettext("Photos and videos for this page show here"),
                        ),
                    }
                };
                self.nothing.set_icon_name(Some(icon));
                self.nothing.set_title(&title);
                self.nothing.set_description(Some(&description));
                self.stack.set_visible_child_name("nothing");
            }
            // The page's name instead of the view switcher
            self.page_title.set_label(&self.source_title(source));
            self.title_stack.set_visible_child_name("title");
            self.zoom_box.set_visible(false);
            self.select_button.set_visible(false);
            self.select_all_button.set_visible(false);
            if let Some(sort) = self.sort_button.borrow().as_ref() {
                sort.set_visible(false);
            }
        }

        /// The name of a page, as the sidebar shows it
        fn source_title(&self, source: &Source) -> String {
            match source {
                Source::Library => gettext("Library"),
                Source::Favorites => gettext("Favorites"),
                Source::Recent => gettext("Recently Added"),
                Source::Duplicates => gettext("Duplicates"),
                Source::Hidden => gettext("Hidden"),
                Source::Trash => gettext("Recently Deleted"),
                Source::Memories => gettext("On This Day"),
                Source::Kind(kind) => match kind {
                    library::Kind::Panorama => gettext("Panoramas"),
                    library::Kind::Animated => gettext("Animated"),
                    library::Kind::Raw => gettext("RAW"),
                    library::Kind::MotionPhoto => gettext("Motion Photos"),
                },
                Source::Videos => gettext("Videos"),
                Source::Movies => gettext("Movies"),
                Source::Shows => gettext("TV Shows"),
                Source::Comics => gettext("Comics"),
                Source::People => gettext("People"),
                Source::Person(key) => self.person_name(key),
                Source::ComicSeries(id) => self.series(id).map_or_else(|| gettext("Comics"), |series| series.name),
                Source::Show(name) | Source::Place(name) => name.clone(),
                Source::Screenshots(_) => gettext("Screenshots"),
                Source::Albums => gettext("Albums"),
                Source::More => gettext("More"),
                Source::Map => gettext("Map"),
                Source::Places | Source::Area { .. } => gettext("Places"),
                Source::Album(dir) => file_name(dir),
                Source::Cloud(dir) => cloud_name(dir).1,
                // The device's own name, like "iPhone", not its address
                Source::Device(dir) => self
                    .volumes
                    .borrow()
                    .as_ref()
                    .and_then(|volumes| {
                        volumes
                            .mounts()
                            .into_iter()
                            .find(|mount| mount.root().path().is_some_and(|root| dir.starts_with(root)))
                            .map(|mount| mount.name().to_string())
                    })
                    .unwrap_or_else(|| file_name(dir)),
            }
        }

        /// Year and month cards
        fn fill_cards(&self) {
            let obj = self.obj();
            self.years.remove_all();
            while let Some(child) = self.months_box.first_child() {
                self.months_box.remove(&child);
            }
            let shown = self.shown();
            let mut years: Vec<(i32, Vec<&Item>)> = Vec::new();
            let mut months: Vec<((i32, u32), Vec<&Item>)> = Vec::new();
            for item in shown.iter() {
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
                let card = self.card(Some(list[0]), &year.to_string(), &count_text(list.iter().copied()), 248);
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
            // Months under their year, each card named by its month only
            let mut flow: Option<gtk::FlowBox> = None;
            let mut flow_year = None;
            for ((year, month), list) in months {
                if flow_year != Some(year) {
                    flow_year = Some(year);
                    let heading = gtk::Label::new(Some(&year.to_string()));
                    heading.add_css_class("title-3");
                    heading.set_halign(gtk::Align::Start);
                    heading.set_margin_start(18);
                    heading.set_margin_top(if flow.is_none() { 18 } else { 24 });
                    self.months_box.append(&heading);
                    let new_flow = card_flow();
                    self.months_box.append(&new_flow);
                    flow = Some(new_flow);
                }
                let card = self.card(Some(list[0]), &month_name(month), &count_text(list.iter().copied()), 184);
                on_click(&card, glib::clone!(
                    #[weak]
                    obj,
                    move || {
                        obj.imp().switcher.set_active_name(Some("all"));
                        obj.imp().scroll_to_month(year, month);
                    }
                ));
                if let Some(flow) = &flow {
                    flow.append(&card);
                }
            }
        }

        /// A card with a cover photo, a title and the number of items
        fn card(&self, cover: Option<&Item>, title: &str, caption: &str, size: i32) -> gtk::Overlay {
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
            let caption = gtk::Label::new(Some(caption));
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

        /// A named collection's card: a square cover with its name and count
        /// under it, as albums look in photo apps
        fn cover_card(&self, cover: Option<&Item>, title: &str, caption: &str, size: i32) -> gtk::Overlay {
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
            picture.add_css_class("gallery-cover-picture");
            let label = gtk::Label::new(Some(title));
            label.add_css_class("gallery-cover-title");
            label.set_halign(gtk::Align::Start);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_margin_top(6);
            let caption = gtk::Label::new(Some(caption));
            caption.add_css_class("caption");
            caption.add_css_class("dimmed");
            caption.set_halign(gtk::Align::Start);
            let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
            column.append(&picture);
            column.append(&label);
            column.append(&caption);
            let overlay = gtk::Overlay::new();
            overlay.set_child(Some(&column));
            overlay.add_css_class("gallery-cover");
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
            self.picture_fit(path, size, size, gtk::ContentFit::Cover)
        }

        /// As `picture`, `width` by `height`, the photo fitted as `fit` says
        fn picture_fit(&self, path: &Path, width: i32, height: i32, fit: gtk::ContentFit) -> gtk::Overlay {
            let size = width.max(height);
            let sizer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            sizer.set_size_request(width, height);
            sizer.add_css_class("gallery-sizer");
            let picture = gtk::Picture::new();
            picture.set_content_fit(fit);
            picture.add_css_class("gallery-thumbnail");
            let frame = gtk::Overlay::new();
            frame.set_child(Some(&sizer));
            frame.add_overlay(&picture);
            frame.set_overflow(gtk::Overflow::Hidden);
            let path = path.to_path_buf();
            picture.set_widget_name(&path.to_string_lossy());
            let thumbnails = Thumbnails::shared();
            // Already in memory: shown at once, so a rebuilt row does not flash
            let in_memory = thumbnails.memory.borrow().get(&path).cloned();
            if let Some(texture) = in_memory {
                picture.set_paintable(Some(&texture));
                sharpen(&picture, size);
                return frame;
            }
            let obj = self.obj().downgrade();
            let weak = picture.downgrade();
            glib::spawn_future_local(async move {
                // The list makes rows well past the screen, so a tile waits
                // until it is on screen or nearly, and gives up once removed
                'wait: loop {
                    let Some(picture) = weak.upgrade() else {
                        return;
                    };
                    if picture.root().is_none() {
                        return;
                    }
                    if !near_screen(&picture) {
                        let Some(obj) = obj.upgrade() else {
                            return;
                        };
                        let (sender, receiver) = async_channel::bounded(1);
                        obj.imp().scroll_waiters.borrow_mut().push(sender);
                        drop((picture, obj));
                        let _ = receiver.recv().await;
                        continue 'wait;
                    }
                    drop(picture);
                    let check = weak.clone();
                    let alive = move || check.upgrade().is_some_and(|p| near_screen(&p));
                    match thumbnails.fetch(&path, alive).await {
                        // Scrolled away before its turn: wait again
                        Fetch::Skipped => continue 'wait,
                        Fetch::Done(texture) => {
                            if let Some(texture) = texture
                                && let Some(picture) = weak.upgrade()
                                && *picture.widget_name() == *path.to_string_lossy()
                            {
                                picture.set_paintable(Some(&texture));
                                fade_in(&picture, 150);
                                sharpen(&picture, size);
                            }
                            return;
                        }
                    }
                }
            });
            frame
        }

        /// Tiles in `scroll` look whether they are on screen when it is
        /// scrolled, laid out or shown
        fn wake_with(&self, scroll: &gtk::ScrolledWindow) {
            let obj = self.obj();
            let adjustment = scroll.vadjustment();
            adjustment.connect_value_changed(glib::clone!(
                #[weak]
                obj,
                move |_| obj.imp().wake_scroll_waiters()
            ));
            adjustment.connect_changed(glib::clone!(
                #[weak]
                obj,
                move |_| obj.imp().wake_scroll_waiters()
            ));
            scroll.connect_map(glib::clone!(
                #[weak]
                obj,
                move |_| obj.imp().wake_scroll_waiters()
            ));
        }

        /// Tiles waiting to come on screen look again, after scrolling, a
        /// new layout or another page
        pub(super) fn wake_scroll_waiters(&self) {
            if self.wake_queued.replace(true) {
                return;
            }
            let obj = self.obj();
            glib::idle_add_local_once(glib::clone!(
                #[weak]
                obj,
                move || {
                    let imp = obj.imp();
                    imp.wake_queued.set(false);
                    let waiters: Vec<_> = imp.scroll_waiters.borrow_mut().drain(..).collect();
                    for waiter in waiters {
                        let _ = waiter.try_send(());
                    }
                    // Big tiles scrolled into view get their larger thumbnails
                    if let Some(list) = imp.list.borrow().as_ref() {
                        sharpen_tiles(list.upcast_ref(), imp.tile_px.get());
                    }
                }
            ));
        }

        /// Month titles and rows of tiles for the all-photos list
        pub(super) fn fill_rows(&self) {
            let columns = self.columns.get().max(1);
            let mut new_rows = Vec::new();
            if self.source.borrow().as_ref() == Some(&Source::Duplicates) {
                // One group of copies after another
                let query = self.search.text().to_lowercase();
                for group in self.duplicates.borrow().iter() {
                    let group: Vec<Item> = group
                        .iter()
                        .filter(|item| query.is_empty() || matches_search(item, &query))
                        .cloned()
                        .collect();
                    if group.len() < 2 {
                        continue;
                    }
                    let (year, month) = year_month(group[0].date);
                    new_rows.push(Row::Month {
                        title: month_title(year, month),
                        count: count_text(&group),
                        year,
                    });
                    self.push_tiles(&mut new_rows, &group, columns);
                }
                self.set_timeline(new_rows);
                return;
            }
            // Series: a heading for each show's season, its episodes in order
            if self.source.borrow().as_ref() == Some(&Source::Shows) {
                let mut episodes: Vec<(library::Episode, Item)> = self
                    .shown()
                    .iter()
                    .filter_map(|item| Some((library::episode(&item.path)?, item.clone())))
                    .collect();
                episodes.sort_by(|a, b| a.0.cmp(&b.0));
                let mut start = 0;
                while start < episodes.len() {
                    let (show, season) = (episodes[start].0.show.clone(), episodes[start].0.season);
                    let end = episodes[start..]
                        .iter()
                        .position(|(episode, _)| episode.show != show || episode.season != season)
                        .map_or(episodes.len(), |n| start + n);
                    new_rows.push(Row::Month {
                        title: gettext_f("{} · Season {}", [show, season.to_string()]),
                        count: count_text(episodes[start..end].iter().map(|(_, item)| item)),
                        year: season as i32,
                    });
                    let items: Vec<Item> = episodes[start..end].iter().map(|(_, item)| item.clone()).collect();
                    self.push_tiles(&mut new_rows, &items, columns);
                    start = end;
                }
                self.set_timeline(new_rows);
                return;
            }
            let shown = self.shown();
            self.dates
                .replace(shown.iter().map(|item| (item.path.clone(), item.date)).collect());
            // Sorted by size or type: a heading for each size or type; by
            // name: no headings
            let order = settings().string("gallery-sort");
            if matches!(order.as_str(), "name" | "size" | "type") {
                let group = |item: &Item| -> String {
                    match order.as_str() {
                        "size" => size_group(std::fs::metadata(&item.path).map_or(0, |m| m.len())),
                        "type" => item
                            .path
                            .extension()
                            .map(|x| x.to_string_lossy().to_uppercase())
                            .map(|x| if x == "JPG" { "JPEG".to_owned() } else { x })
                            .unwrap_or_default(),
                        _ => String::new(),
                    }
                };
                let mut start = 0;
                while start < shown.len() {
                    let title = group(&shown[start]);
                    let end = shown[start..]
                        .iter()
                        .position(|item| group(item) != title)
                        .map_or(shown.len(), |n| start + n);
                    if !title.is_empty() {
                        new_rows.push(Row::Month { title, count: count_text(&shown[start..end]), year: 0 });
                    }
                    self.push_tiles(&mut new_rows, &shown[start..end], columns);
                    start = end;
                }
                self.set_timeline(new_rows);
                return;
            }
            let mut start = 0;
            while start < shown.len() {
                let (year, month) = year_month(shown[start].date);
                let end = shown[start..]
                    .iter()
                    .position(|item| year_month(item.date) != (year, month))
                    .map_or(shown.len(), |n| start + n);
                new_rows.push(Row::Month {
                    title: month_title(year, month),
                    count: count_text(&shown[start..end]),
                    year,
                });
                self.push_tiles(&mut new_rows, &shown[start..end], columns);
                start = end;
            }
            self.set_timeline(new_rows);
        }

        /// The width justified rows fill, when whole photos show
        fn justify_width(&self) -> Option<i32> {
            if !settings().boolean("library-whole-photos") {
                return None;
            }
            let width = self.list.borrow().as_ref()?.width();
            // Row margins and the list's own row padding, as for squares
            (width > 0).then_some(width - 24 - 12)
        }

        /// Rows of `items`: squares in `columns`, or justified whole photos
        fn push_tiles(&self, rows: &mut Vec<Row>, items: &[Item], columns: usize) {
            match self.justify_width() {
                Some(width) => {
                    self.justified_width.set(width);
                    for (items, height, full) in justify(items, width, self.tile_size()) {
                        rows.push(Row::Tiles(items, height, full));
                    }
                }
                None => {
                    for chunk in items.chunks(columns) {
                        rows.push(Row::Tiles(chunk.to_vec(), 0, false));
                    }
                }
            }
        }

        fn fill_row(&self, container: &gtk::Box, row: &Row) {
            // Looked at once laid out
            self.wake_scroll_waiters();
            while let Some(child) = container.first_child() {
                container.remove(&child);
            }
            container.set_margin_start(12);
            container.set_margin_end(12);
            match row {
                Row::Month { title, count, .. } => {
                    container.set_margin_top(18);
                    container.set_margin_bottom(6);
                    // Ends where the tiles end, which leave room for the
                    // list's own padding
                    container.set_margin_end(24);
                    let label = gtk::Label::new(Some(title));
                    label.add_css_class("title-4");
                    label.set_hexpand(true);
                    label.set_halign(gtk::Align::Start);
                    let count = gtk::Label::new(Some(count));
                    count.add_css_class("dimmed");
                    container.append(&label);
                    container.append(&count);
                }
                Row::Tiles(items, 0, _) => {
                    container.set_margin_top(0);
                    container.set_margin_bottom(TILE_GAP);
                    let size = match self.tile_px.get() {
                        0 => self.tile_size(),
                        size => size,
                    };
                    for item in items {
                        container.append(&self.tile(item, size, size));
                    }
                }
                Row::Tiles(items, height, full) => {
                    container.set_margin_top(0);
                    container.set_margin_bottom(TILE_GAP);
                    let height = *height;
                    let gaps = TILE_GAP * (items.len() as i32 - 1);
                    let natural: Vec<f64> = items.iter().map(|item| aspect(item) * f64::from(height)).collect();
                    // A full row spans exactly the width: each edge is rounded
                    // from its exact place, so the gaps stay even and the
                    // rounding is shared out
                    let total: f64 = natural.iter().sum();
                    let span = if *full { f64::from(self.justified_width.get() - gaps) } else { total };
                    let mut widths = Vec::with_capacity(items.len());
                    let mut start = 0.;
                    for width in &natural {
                        let end = start + width * span / total.max(1.);
                        widths.push(end.round() as i32 - start.round() as i32);
                        start = end;
                    }
                    for (item, width) in items.iter().zip(widths) {
                        container.append(&self.tile(item, width.max(1), height));
                    }
                }
            }
        }

        fn tile(&self, item: &Item, width: i32, height: i32) -> gtk::Overlay {
            let obj = self.obj();
            let tile = gtk::Overlay::new();
            // Justified tiles already have the photo's shape, so every tile
            // is filled and the gaps between them stay even
            let picture = self.picture_fit(&item.path, width, height, gtk::ContentFit::Cover);
            if let Some(sizer) = picture.child() {
                sizer.add_css_class("gallery-tile-picture");
            }
            tile.set_child(Some(&picture));
            if item.video {
                let badge = gtk::Box::new(gtk::Orientation::Horizontal, 3);
                badge.append(&gtk::Image::from_icon_name("glance-play-symbolic"));
                if let Some(seconds) = item.duration {
                    let length = gtk::Label::new(Some(&format!("{}:{:02}", seconds / 60, seconds % 60)));
                    length.add_css_class("numeric");
                    badge.append(&length);
                }
                badge.add_css_class("gallery-badge");
                badge.set_halign(gtk::Align::Start);
                badge.set_valign(gtk::Align::End);
                badge.set_can_target(false);
                tile.add_overlay(&badge);

                // A short silent preview while the pointer rests on it
                let hover = gtk::EventControllerMotion::new();
                let path = item.path.clone();
                hover.connect_enter(glib::clone!(
                    #[weak]
                    tile,
                    move |_, _, _| start_preview(&tile, &path)
                ));
                hover.connect_leave(glib::clone!(
                    #[weak]
                    tile,
                    move |_| stop_preview(&tile)
                ));
                tile.add_controller(hover);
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
                    } else {
                        imp.open_growing(tile.upcast_ref(), &path);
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

            // Selected tiles are dragged onto an album
            let drag = gtk::DragSource::new();
            drag.set_actions(gdk::DragAction::COPY);
            drag.connect_prepare(glib::clone!(
                #[weak]
                obj,
                #[weak]
                tile,
                #[upgrade_or]
                None,
                move |_, _, _| {
                    let imp = obj.imp();
                    if imp.drag_selecting.get() || !tile.has_css_class("selected") {
                        return None;
                    }
                    let paths: Vec<String> = imp
                        .selection
                        .borrow()
                        .iter()
                        .map(|path| path.to_string_lossy().to_string())
                        .collect();
                    Some(gdk::ContentProvider::for_value(
                        &format!("{ITEMS_PREFIX}{}", paths.join("\n")).to_value(),
                    ))
                }
            ));
            tile.add_controller(drag);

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


        /// Puts `rows` in the timeline, each as high as it is laid out, and
        /// the months on the scrubber
        fn set_timeline(&self, rows: Vec<Row>) {
            let Some(timeline) = self.list.borrow().clone() else {
                return;
            };
            let heights = self.row_heights(&rows);
            let rows = Rc::new(rows);
            self.rows.replace(rows.clone());
            let obj = self.obj().downgrade();
            timeline.set_rows(&heights, move |index| {
                let container = gtk::Box::new(gtk::Orientation::Horizontal, TILE_GAP);
                if let Some(obj) = obj.upgrade()
                    && let Some(row) = rows.get(index)
                {
                    obj.imp().fill_row(&container, row);
                }
                container.upcast()
            });
            self.update_months();
        }

        /// Height of each row as laid out
        fn row_heights(&self, rows: &[Row]) -> Vec<i32> {
            let tile = match self.tile_px.get() {
                0 => self.tile_size(),
                size => size,
            };
            rows.iter()
                .map(|row| match row {
                    Row::Month { .. } => HEADER_HEIGHT,
                    Row::Tiles(_, 0, _) => tile + TILE_GAP,
                    Row::Tiles(_, height, _) => height + TILE_GAP,
                })
                .collect()
        }

        /// The months on the scrubber, at the top of their headings
        fn update_months(&self) {
            let rows = self.rows.borrow().clone();
            let mut months = Vec::new();
            // Years only make sense when the headings are months
            let by_date = !matches!(settings().string("gallery-sort").as_str(), "name" | "size" | "type")
                && !matches!(
                    self.source.borrow().as_ref(),
                    Some(Source::Shows | Source::Duplicates | Source::Trash)
                );
            if !by_date {
                self.scrubber.set_months(Vec::new(), 0.);
                return;
            }
            let mut top = 0;
            for (row, height) in rows.iter().zip(self.row_heights(&rows)) {
                if let Row::Month { title, year, .. } = row {
                    months.push(scrubber::Month { year: *year, title: title.clone(), top: top as f64 });
                }
                top += height;
            }
            self.scrubber.set_months(months, top as f64);
            self.update_scrubber_view();
        }

        fn update_scrubber_view(&self) {
            if let Some(adjustment) = self.list.borrow().as_ref().and_then(|list| list.vadjustment()) {
                self.scrubber.set_view(adjustment.value(), adjustment.page_size());
            }
        }

        fn scroll_to_row(&self, matches: impl Fn(&Row) -> bool) {
            let Some(list) = self.list.borrow().clone() else {
                return;
            };
            let index = self.rows.borrow().iter().position(matches);
            if let Some(index) = index {
                list.scroll_to_row(index);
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
            let items = self.items.borrow().clone();
            // Photos
            let mut sources = vec![Source::Library, Source::Favorites];
            // People, when a photo server knows them
            if crate::cloud::accounts().iter().any(|account| crate::cloud::knows_people(account.service)) {
                sources.push(Source::People);
            }
            if items.iter().any(|item| is_memory(item) && !crate::comic::is_comic(&item.path)) {
                sources.push(Source::Memories);
            }
            if let Some(dir) = library::screenshots_dir() {
                sources.push(Source::Screenshots(dir));
            }
            // Videos
            let first_video = sources.len();
            sources.push(Source::Videos);
            if items.iter().any(library::is_movie) {
                sources.push(Source::Movies);
            }
            if items.iter().any(|item| library::episode(&item.path).is_some()) {
                sources.push(Source::Shows);
            }
            // Reading: comics and manga, when there are some
            let first_reading = sources.len();
            if items.iter().any(|item| crate::comic::is_comic(&item.path)) {
                sources.push(Source::Comics);
            }
            // Places
            let first_place = sources.len();
            sources.push(Source::Map);
            sources.push(Source::Places);
            // Albums, the pinned ones under them
            let first_album = sources.len();
            sources.push(Source::Albums);
            let pinned: Vec<PathBuf> = settings()
                .strv("pinned-albums")
                .iter()
                .map(|path| PathBuf::from(path.as_str()))
                .filter(|path| path.is_dir())
                .collect();
            sources.extend(pinned.into_iter().map(Source::Album));
            // Cloud accounts, each with its whole library
            let first_cloud = sources.len();
            sources.extend(crate::cloud::accounts().iter().map(|account| Source::Cloud(account.dir())));
            let first_device = sources.len();
            let mut device_icons = HashMap::new();
            if let Some(volumes) = self.volumes.borrow().as_ref() {
                let mounts = volumes.mounts();
                // iPhones: GNOME opens only an app's documents over AFC, and
                // the camera view often lists nothing; the photos are in
                // DCIM of the whole storage, which is opened here
                let afc_host = |mount: &gio::Mount| {
                    let root = mount.root();
                    (root.uri_scheme().as_deref() == Some("afc")).then(|| {
                        let uri = root.uri().to_string();
                        uri["afc://".len()..].split('/').next().unwrap_or_default().to_owned()
                    })
                };
                let mut iphones = HashSet::new();
                for mount in &mounts {
                    let Some(host) = afc_host(mount) else { continue };
                    let id = host.split(':').next().unwrap_or_default().to_owned();
                    if host.contains(':') {
                        if self.afc_opened.borrow_mut().insert(id.clone())
                            && !mounts.iter().any(|other| afc_host(other).as_deref() == Some(id.as_str()))
                        {
                            gio::File::for_uri(&format!("afc://{id}/")).mount_enclosing_volume(
                                gio::MountMountFlags::NONE,
                                None::<&gio::MountOperation>,
                                None::<&gio::Cancellable>,
                                |_| {},
                            );
                        }
                    } else if mount.root().path().is_some_and(|path| path.join("DCIM").is_dir()) {
                        iphones.insert(id.replace('-', ""));
                    }
                }
                for mount in mounts {
                    if mount.is_shadowed() || !(mount.can_unmount() || mount.can_eject()) {
                        continue;
                    }
                    let root = mount.root();
                    let Some(path) = root.path() else {
                        continue;
                    };
                    let scheme = root.uri_scheme().unwrap_or_default();
                    if scheme == "afc" {
                        // Only the whole storage, shown as its photos
                        let dcim = path.join("DCIM");
                        if afc_host(&mount).is_some_and(|host| host.contains(':')) || !dcim.is_dir() {
                            continue;
                        }
                        device_icons.insert(dcim.clone(), ("glance-phone-symbolic", mount.name().to_string()));
                        sources.push(Source::Device(dcim));
                        continue;
                    }
                    // The empty camera view of an iPhone shown above
                    let uri = root.uri().to_string();
                    if scheme == "gphoto2" && iphones.iter().any(|id| uri.contains(id.as_str())) {
                        continue;
                    }
                    let icon = match scheme.as_str() {
                        "gphoto2" => "glance-camera-symbolic",
                        "mtp" => "glance-phone-symbolic",
                        // A phone mounted by other tools, such as ifuse,
                        // goes by its name
                        _ if mount.name().to_lowercase().contains("phone") => "glance-phone-symbolic",
                        _ if mount.can_eject() => "glance-usb-symbolic",
                        _ => "glance-storage-symbolic",
                    };
                    device_icons.insert(path.clone(), (icon, mount.name().to_string()));
                    sources.push(Source::Device(path));
                }
            }
            // More: the rarely used ones, folded away unless opened
            sources.push(Source::More);
            let first_more = sources.len();
            for kind in library::Kind::ALL {
                if items.iter().any(|item| library::is_kind(item, kind)) {
                    sources.push(Source::Kind(kind));
                }
            }
            sources.push(Source::Duplicates);
            sources.push(Source::Trash);
            let more_open = settings().boolean("sidebar-more-open");

            // The page shown stays, also one without a row of its own such as
            // an album or a place; only a device that went away goes back
            let current = self.source.borrow().clone().unwrap_or(Source::Library);
            let device_gone = matches!(current, Source::Device(_)) && !sources.contains(&current);
            let selected = if device_gone { Source::Library } else { current };
            self.sidebar.remove_all();
            let mut headers = HashMap::new();
            let mut select = None;
            for (index, source) in sources.iter().enumerate() {
                let (icon, label) = match source {
                    Source::Library => ("glance-library-symbolic", gettext("Library")),
                    Source::Favorites => ("glance-heart-symbolic", gettext("Favorites")),
                    Source::Recent => ("glance-clock-symbolic", gettext("Recently Added")),
                    Source::Duplicates => ("glance-duplicates-symbolic", gettext("Duplicates")),
                    Source::Hidden => ("glance-hidden-symbolic", gettext("Hidden")),
                    Source::Trash => ("glance-trash-symbolic", gettext("Recently Deleted")),
                    Source::Memories => ("glance-calendar-symbolic", gettext("On This Day")),
                    Source::Kind(kind) => match kind {
                        library::Kind::Panorama => ("glance-panorama-symbolic", gettext("Panoramas")),
                        library::Kind::Animated => ("glance-gif-symbolic", gettext("Animated")),
                        library::Kind::Raw => ("glance-raw-symbolic", gettext("RAW")),
                        library::Kind::MotionPhoto => ("glance-live-symbolic", gettext("Motion Photos")),
                    },
                    Source::Videos => ("glance-video-symbolic", gettext("Videos")),
                    Source::Movies => ("glance-movie-symbolic", gettext("Movies")),
                    Source::Comics | Source::ComicSeries(_) => ("glance-comics-symbolic", gettext("Comics")),
                    Source::People | Source::Person(_) => ("glance-people-symbolic", gettext("People")),
                    Source::Shows | Source::Show(_) => ("glance-tv-symbolic", gettext("TV Shows")),
                    Source::Screenshots(_) => ("glance-screenshots-symbolic", gettext("Screenshots")),
                    Source::Albums => ("glance-albums-symbolic", gettext("All Albums")),
                    Source::More => ("", gettext("More")),
                    Source::Map => ("glance-map-symbolic", gettext("Map")),
                    Source::Places => ("glance-places-symbolic", gettext("Places")),
                    Source::Area { .. } | Source::Place(_) => ("glance-places-symbolic", gettext("Places")),
                    Source::Album(dir) => ("glance-folder-symbolic", file_name(dir)),
                    Source::Cloud(dir) => cloud_name(dir),
                    Source::Device(path) => device_icons
                        .get(path)
                        .map(|(icon, name)| (*icon, name.clone()))
                        .unwrap_or(("glance-storage-symbolic", file_name(path))),
                };
                let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                let row = gtk::ListBoxRow::new();
                if *source == Source::More {
                    // A disclosure row: the arrow first, so it reads as
                    // something to open, not as a group's name
                    let arrow = gtk::Image::from_icon_name(if more_open {
                        "glance-chevron-down-symbolic"
                    } else {
                        "glance-right-symbolic"
                    });
                    arrow.add_css_class("dimmed");
                    row_box.append(&arrow);
                    let text = gtk::Label::new(Some(&label));
                    text.add_css_class("dimmed");
                    text.set_halign(gtk::Align::Start);
                    text.set_hexpand(true);
                    row_box.append(&text);
                    row.set_selectable(false);
                    row.add_css_class("sidebar-more");
                    row.set_tooltip_text(Some(&if more_open { gettext("Fold") } else { gettext("Show More") }));
                } else {
                    // Pinned albums: just their names, under All Albums
                    if !matches!(source, Source::Album(_)) {
                        row_box.append(&gtk::Image::from_icon_name(icon));
                    }
                    let text = gtk::Label::new(Some(&label));
                    text.set_ellipsize(gtk::pango::EllipsizeMode::End);
                    row_box.append(&text);
                }
                row.set_child(Some(&row_box));
                // Pinned albums sit under All Albums
                if matches!(source, Source::Album(_)) {
                    row_box.set_margin_start(28);
                    row.add_css_class("pinned-album");
                }
                // The More group shows its rows only when opened
                if index >= first_more && !more_open && *source != selected {
                    row.set_visible(false);
                }
                // Each group named, with space before it and no lines
                let header = if index == 0 {
                    Some(Some(gettext("Photos")))
                } else if index == first_video {
                    Some(Some(gettext("Videos")))
                } else if index == first_reading && first_reading < first_place {
                    Some(Some(gettext("Reading")))
                } else if index == first_place {
                    Some(Some(gettext("Places")))
                } else if index == first_album {
                    Some(Some(gettext("Albums")))
                } else if index == first_cloud && first_cloud < first_device {
                    Some(Some(gettext("Synced")))
                // Devices only when there are some before the More row
                } else if index == first_device && first_device + 1 < first_more {
                    Some(Some(gettext("Devices")))
                } else if index + 1 == first_more {
                    // Space above the More row, which names itself
                    Some(None)
                } else {
                    None
                };
                if let Some(title) = header {
                    headers.insert(index, title);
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
                    // Goes with the row, when the sidebar is filled again
                    row.connect_destroy(glib::clone!(
                        #[weak]
                        popover,
                        move |_| popover.unparent()
                    ));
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
            self.sidebar_headers.replace(headers);
            self.more_index.set(usize::MAX);
            self.sidebar.invalidate_headers();
            self.source.replace(Some(selected));
            self.sidebar.select_row(select.as_ref());
            if device_gone {
                self.refresh();
            }
        }

        /// Shows `source`, scanning it first when it is a device
        /// Shows `source`, opened from `parent`, which the back button
        /// returns to
        fn show_source_from(&self, source: Source, parent: Source) {
            self.show_source(source);
            self.back_to.replace(Some(parent));
            self.back_button.set_visible(true);
        }

        /// A two-finger swipe down on a photo that fits the window shrinks
        /// it away and goes back to the grid; let go early, it comes back
        fn connect_swipe_down(&self) {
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
                    let fits = obj
                        .root()
                        .and_downcast::<crate::widgets::LpWindow>()
                        .and_then(|window| window.image_view().current_image())
                        .is_none_or(|image| image.is_best_fit());
                    let started = imp.viewer.progress() > 0.;
                    // Only over the photo, not the properties beside it
                    let on_photo = imp.swipe_pointer.get().is_some_and(|(x, y)| {
                        imp.viewer
                            .pick(x, y, gtk::PickFlags::DEFAULT)
                            .and_then(|widget| {
                                widget.ancestor(crate::widgets::LpImageView::static_type())
                            })
                            .is_some()
                    });
                    let down = finger_sign(controller) * dy;
                    if !fits
                        || (!started && !on_photo)
                        || controller.unit() != gdk::ScrollUnit::Surface
                        || controller
                            .current_event_state()
                            .contains(gdk::ModifierType::CONTROL_MASK)
                        || (!started && (down <= 0. || dy.abs() <= dx.abs() * 1.5))
                    {
                        return glib::Propagation::Proceed;
                    }
                    if let Some(animation) = imp.swipe_animation.take() {
                        animation.pause();
                    }
                    imp.set_swipe((imp.viewer.progress() + down / 400.).clamp(0., 1.));
                    glib::Propagation::Stop
                }
            ));
            swipe.connect_scroll_end(glib::clone!(
                #[weak]
                obj,
                move |_| {
                    let imp = obj.imp();
                    let from = imp.viewer.progress();
                    if from <= 0. {
                        return;
                    }
                    imp.settle_swipe(from > 0.3);
                }
            ));
            self.viewer.add_controller(swipe);
            self.connect_swipe_pointer();
        }

        /// Opens `path`, growing out of `tile`, as Apple Photos does
        pub(super) fn open_growing(&self, tile: &gtk::Widget, path: &Path) {
            let origin = tile.compute_bounds(&self.pages);
            // A video's player has no still picture to grow
            let video = crate::widgets::image_page::is_video(&gio::File::for_path(path))
                || crate::comic::is_comic(path);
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
        pub(super) fn grow_photo(&self) {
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
        pub(super) fn settle_swipe(&self, leave: bool) {
            let obj = self.obj();
            let imp = self;
            let from = imp.viewer.progress();
            {
                {
                    let target = adw::CallbackAnimationTarget::new(glib::clone!(
                        #[weak]
                        obj,
                        move |value| obj.imp().set_swipe(value)
                    ));
                    let animation = adw::TimedAnimation::new(
                        &imp.viewer,
                        from,
                        if leave { 1. } else { 0. },
                        200,
                        target,
                    );
                    animation.set_easing(adw::Easing::EaseOutCubic);
                    animation.connect_done(glib::clone!(
                        #[weak]
                        obj,
                        move |_| {
                            let imp = obj.imp();
                            let viewer_shown =
                                imp.pages.visible_child_name().as_deref() == Some("viewer");
                            if !viewer_shown {
                                imp.set_swipe(0.);
                                imp.viewer.set_origin(None);
                            } else if !leave {
                                imp.viewer.set_origin(None);
                            } else if leave {
                                imp.go_back();
                                // Shown again as usual once the grid is in front
                                glib::timeout_add_local_once(
                                    std::time::Duration::from_millis(200),
                                    glib::clone!(
                                        #[weak]
                                        obj,
                                        move || {
                                            obj.imp().set_swipe(0.);
                                            obj.imp().viewer.set_origin(None);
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

        fn connect_swipe_pointer(&self) {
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
        fn set_swipe(&self, progress: f64) {
            let window = self
                .viewer
                .child()
                .and_downcast::<crate::widgets::LpImageWindow>();
            // Only the photo or video shrinks; the rest fades
            if progress > 0. && self.viewer.progress() <= 0. {
                let view = window.as_ref().map(|window| window.image_view());
                let focus = view.as_ref().and_then(|view| {
                    view.current_image().map(|image| {
                        let bounds = image.displayed_bounds();
                        (image.upcast::<gtk::Widget>(), Some(bounds))
                    })
                });
                self.viewer
                    .set_focus(focus.as_ref().map(|(widget, clip)| (widget, *clip)));
            } else if progress <= 0. {
                self.viewer.set_focus(None);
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

        /// Back from a photo to the grid, or from an album or show to the
        /// page it was opened from; whether there was somewhere to go
        fn go_back(&self) -> bool {
            if self.pages.visible_child_name().as_deref() == Some("viewer") {
                let _ = self.obj().activate_action("win.show-gallery", None);
                true
            } else if self.pages.visible_child_name().as_deref() == Some("reader") {
                self.reader.close();
                true
            } else if self.back_button.is_visible() {
                self.back_button.emit_clicked();
                true
            } else {
                false
            }
        }

        /// Hides the sidebar while a film or show is open; it comes back
        /// on leaving them
        fn hide_sidebar_for_media(&self) {
            if self.sidebar_before_media.get().is_none() {
                self.sidebar_before_media.set(Some(self.split.shows_sidebar()));
            }
            self.split.set_show_sidebar(false);
        }

        pub(super) fn show_source(&self, source: Source) {
            if !matches!(source, Source::Show(_))
                && let Some(shown) = self.sidebar_before_media.take()
            {
                self.split.set_show_sidebar(shown);
            }
            self.back_to.replace(None);
            self.back_button.set_visible(false);
            self.select_button.set_active(false);
            // Hidden locks again once left
            if source != Source::Hidden {
                self.hidden_unlocked.set(false);
            } else if !self.hidden_unlocked.get() {
                self.unlock_hidden();
                return;
            }
            if source == Source::Duplicates {
                self.stack.set_visible_child_name("loading");
                let items: Vec<Item> = self
                    .items
                    .borrow()
                    .iter()
                    // Only files here: a photo and its copy in the cloud are
                    // no duplicates, and neither is to be deleted
                    .filter(|item| !crate::comic::is_comic(&item.path) && !crate::cloud::is_remote(&item.path))
                    .cloned()
                    .collect();
                let obj = self.obj();
                glib::spawn_future_local(glib::clone!(
                    #[weak]
                    obj,
                    async move {
                        let groups = gio::spawn_blocking(move || find_duplicates(&items))
                            .await
                            .unwrap_or_default();
                        let imp = obj.imp();
                        imp.duplicates.replace(groups);
                        imp.refresh();
                    }
                ));
            }
            // Nobody was found the last time: asked again
            if source == Source::People && self.people.borrow().is_empty() {
                self.people_known.set(false);
            }
            if source == Source::Trash {
                let obj = self.obj();
                glib::spawn_future_local(glib::clone!(
                    #[weak]
                    obj,
                    async move {
                        let trash = gio::spawn_blocking(library::trashed).await.unwrap_or_default();
                        let imp = obj.imp();
                        imp.trash.replace(trash);
                        imp.refresh();
                    }
                ));
            }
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
            // Each page opens in its own view, All Photos at first
            let view = self
                .views
                .borrow()
                .get(&format!("{source:?}"))
                .copied()
                .unwrap_or(View::All);
            self.view.set(Some(view));
            self.source.replace(Some(source));
            self.restoring_view.set(true);
            self.switcher.set_active_name(Some(match view {
                View::Years => "years",
                View::Months => "months",
                View::All => "all",
            }));
            self.restoring_view.set(false);
            self.refresh();
        }

        /// The viewer's menu opens from the sidebar while a photo or video
        /// shows here, so there is one menu; it stays the viewer's, whose
        /// actions its items use
        pub(super) fn sync_menu(&self) {
            let viewer = (self.pages.visible_child_name().as_deref() == Some("viewer"))
                .then(|| self.viewer.child().and_downcast::<crate::widgets::LpImageWindow>())
                .flatten();
            if let Some(viewer) = viewer {
                if self.borrowed_menu.borrow().as_ref().is_some_and(|(v, _)| v == &viewer) {
                    return;
                }
                self.give_back_menu();
                let button = viewer.primary_menu_button();
                if let Some(popover) = button.popover() {
                    button.set_popover(None::<&gtk::Popover>);
                    button.set_visible(false);
                    popover.set_parent(&viewer);
                    self.borrowed_menu.replace(Some((viewer, popover)));
                    self.menu_button.set_visible(false);
                    self.viewer_menu_button.set_visible(true);
                }
            } else {
                self.give_back_menu();
            }
        }

        fn give_back_menu(&self) {
            let Some((viewer, popover)) = self.borrowed_menu.take() else {
                return;
            };
            popover.popdown();
            popover.unparent();
            let button = viewer.primary_menu_button();
            button.set_popover(Some(&popover));
            button.set_visible(true);
            self.viewer_menu_button.set_visible(false);
            self.menu_button.set_visible(true);
        }

        /// The year and month cards, when those views show, once per refresh
        fn ensure_cards(&self) {
            if self.cards_dirty.replace(false) {
                self.fill_cards();
            }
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
            // Whole photos fitted into their squares, or squares filled
            actions.add_action(&settings().create_action("library-whole-photos"));
            settings().connect_changed(
                Some("library-whole-photos"),
                glib::clone!(
                    #[weak]
                    obj,
                    move |_, _| {
                        // Justified rows of whole photos, or squares
                        obj.imp().fill_rows();
                    }
                ),
            );
            settings().connect_changed(
                Some("gallery-sort"),
                glib::clone!(
                    #[weak]
                    obj,
                    move |_, _| obj.imp().refresh()
                ),
            );
            // From Preferences: videos in the Library, and small images
            settings().connect_changed(
                Some("library-videos"),
                glib::clone!(
                    #[weak]
                    obj,
                    move |_, _| obj.imp().refresh()
                ),
            );
            settings().connect_changed(
                Some("skip-small-images"),
                glib::clone!(
                    #[weak]
                    obj,
                    move |_, _| obj.rescan()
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
                    // All at once, saved and shown once
                    {
                        let mut favorites = imp.favorites.borrow_mut();
                        for path in selected {
                            if all {
                                favorites.remove(&path);
                            } else {
                                favorites.insert(path);
                            }
                        }
                        library::save_favorites(&favorites);
                    }
                    imp.leave_selection();
                    imp.refresh();
                }
            ));
            actions.add_action(&favorite);

            for (name, list) in [("archive", "archive"), ("hide", "hidden")] {
                let action = gio::SimpleAction::new(name, None);
                action.connect_activate(glib::clone!(
                    #[weak]
                    obj,
                    move |_, _| obj.imp().toggle_marked(list)
                ));
                actions.add_action(&action);
            }

            let copy_to = gio::SimpleAction::new("copy-to", Some(glib::VariantTy::STRING));
            copy_to.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, target| {
                    if let Some(album) = target.and_then(|x| x.get::<String>()) {
                        obj.imp().copy_selection_to(PathBuf::from(album));
                    }
                }
            ));
            actions.add_action(&copy_to);

            let album_sort = gio::SimpleAction::new_stateful(
                "album-sort",
                Some(glib::VariantTy::STRING),
                &settings().string("album-sort").to_variant(),
            );
            album_sort.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |action, target| {
                    if let Some(order) = target.and_then(|x| x.get::<String>()) {
                        let _ = settings().set_string("album-sort", &order);
                        action.set_state(&order.to_variant());
                        obj.imp().fill_albums();
                    }
                }
            ));
            actions.add_action(&album_sort);

            let rename_album = gio::SimpleAction::new("rename-album", Some(glib::VariantTy::STRING));
            rename_album.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, target| {
                    if let Some(album) = target.and_then(|x| x.get::<String>()) {
                        obj.imp().rename_album(PathBuf::from(album));
                    }
                }
            ));
            actions.add_action(&rename_album);

            let delete_album = gio::SimpleAction::new("delete-album", Some(glib::VariantTy::STRING));
            delete_album.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, target| {
                    if let Some(album) = target.and_then(|x| x.get::<String>()) {
                        obj.imp().delete_album(PathBuf::from(album));
                    }
                }
            ));
            actions.add_action(&delete_album);

            let set_cover = gio::SimpleAction::new("set-cover", None);
            set_cover.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, _| {
                    let imp = obj.imp();
                    let source = imp.source.borrow().clone();
                    let photo = imp.selection.borrow().iter().next().cloned();
                    if let (Some(Source::Album(album)), Some(photo)) = (source, photo) {
                        let mut covers = library::covers();
                        covers.insert(album, photo);
                        library::save_covers(&covers);
                        imp.leave_selection();
                        imp.toast(&gettext("Album cover changed"));
                    }
                }
            ));
            actions.add_action(&set_cover);

            let rotate = gio::SimpleAction::new("rotate", Some(glib::VariantTy::STRING));
            rotate.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, target| {
                    let right = target.and_then(|x| x.get::<String>()).as_deref() == Some("right");
                    obj.imp().rotate_selection(right);
                }
            ));
            actions.add_action(&rotate);

            let rename = gio::SimpleAction::new("rename", None);
            rename.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, _| obj.imp().rename_selection()
            ));
            actions.add_action(&rename);

            let mark = gio::SimpleAction::new("comics-mark", Some(glib::VariantTy::STRING));
            mark.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, how| {
                    let read = how.and_then(|how| how.str().map(|how| how == "read")).unwrap_or(false);
                    let imp = obj.imp();
                    let Some(Source::ComicSeries(id)) = imp.source.borrow().clone() else {
                        return;
                    };
                    if let Some(series) = imp.series(&id) {
                        crate::comic::mark(&series.books, read);
                    }
                    // Once the menu, which goes with the page, has closed
                    glib::idle_add_local_once(glib::clone!(
                        #[weak]
                        obj,
                        move || obj.imp().refresh()
                    ));
                }
            ));
            actions.add_action(&mark);

            let upload = gio::SimpleAction::new("upload", Some(glib::VariantTy::STRING));
            upload.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, id| {
                    if let Some(id) = id.and_then(|id| id.str().map(str::to_string)) {
                        obj.imp().upload_selection(&id);
                    }
                }
            ));
            actions.add_action(&upload);

            let export = gio::SimpleAction::new("export", None);
            export.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, _| obj.imp().export_selection()
            ));
            actions.add_action(&export);

            let add_to_album = gio::SimpleAction::new("add-to-album", None);
            add_to_album.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, _| obj.imp().add_to_album()
            ));
            actions.add_action(&add_to_album);

            let import = gio::SimpleAction::new("import", None);
            import.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, _| obj.imp().import_device()
            ));
            actions.add_action(&import);

            let restore = gio::SimpleAction::new("restore", None);
            restore.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, _| obj.imp().restore_selection()
            ));
            actions.add_action(&restore);

            let forever = gio::SimpleAction::new("delete-forever", None);
            forever.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, _| obj.imp().delete_selection_forever()
            ));
            actions.add_action(&forever);

            settings().connect_changed(
                Some("library-folders"),
                glib::clone!(
                    #[weak]
                    obj,
                    move |_, _| {
                        obj.imp().items.replace(Rc::new(Vec::new()));
                        obj.load();
                    }
                ),
            );
            settings().connect_changed(
                Some("backup-account"),
                glib::clone!(
                    #[weak]
                    obj,
                    move |_, _| obj.back_up()
                ),
            );
            // Cloud accounts added or removed
            self.cloud_accounts.replace(crate::cloud::accounts());
            crate::cloud::connect_changed(glib::clone!(
                #[weak]
                obj,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    obj.imp().accounts_changed();
                    obj.load();
                    glib::ControlFlow::Continue
                }
            ));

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
                        imp.open_item(open, &path);
                    }
                }
            ));
            actions.add_action(&activate);

            obj.insert_action_group("gallery", Some(&actions));
            self.actions.replace(Some(actions));
        }

        /// Accounts came or went: their rows, the people they know, and the
        /// page of one that is gone
        fn accounts_changed(&self) {
            let accounts = crate::cloud::accounts();
            if *self.cloud_accounts.borrow() == accounts {
                return;
            }
            self.accounts_generation.set(self.accounts_generation.get() + 1);
            self.people.borrow_mut().clear();
            self.people_known.set(false);
            self.person_photos.borrow_mut().clear();
            self.cloud_hits.take();
            let knows = accounts.iter().any(|account| crate::cloud::knows_people(account.service));
            let source = self.source.borrow().clone();
            let next = match source {
                Some(Source::Cloud(dir)) if !accounts.iter().any(|account| account.dir() == dir) => Some(Source::Library),
                Some(Source::People | Source::Person(_)) => Some(if knows { Source::People } else { Source::Library }),
                _ => None,
            };
            self.cloud_accounts.replace(accounts);
            if let Some(next) = next {
                self.show_source(next);
            }
            self.fill_sidebar();
        }

        pub(super) fn enter_selection(&self) {
            self.select_button.set_active(true);
            self.obj().add_css_class("selecting");
            self.selection_bar.set_reveal_child(true);
            self.upload_button.set_visible(!crate::cloud::upload_accounts().is_empty());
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

        /// Opens `path` with the list shown around it, so the viewer moves
        /// through the album or page instead of the folder
        pub(super) fn open_item(&self, open: &OpenCallback, path: &Path) {
            // On a device's page, comics are among the photos
            if crate::comic::is_comic(path) {
                self.open_comic(path, "", vec![path.to_path_buf()]);
                return;
            }
            let shown: Vec<PathBuf> = self
                .shown()
                .iter()
                .filter(|item| !crate::comic::is_comic(&item.path))
                .map(|item| item.path.clone())
                .collect();
            let index = shown.iter().position(|x| x == path).unwrap_or(0);
            // Enough around it to move through, without loading thousands
            let start = index.saturating_sub(300);
            let end = (index + 300).min(shown.len());
            let list = if shown.is_empty() { vec![path.to_path_buf()] } else { shown[start..end].to_vec() };
            open(path, &list, true);
        }

        /// Opens `path` moving through `list`, without the folder strip, as
        /// films and episodes show like in a video player
        fn open_video(&self, path: &Path, list: &[PathBuf]) {
            if let Some(open) = self.open.borrow().as_ref() {
                open(path, list, false);
            }
        }

        /// Selects all copies but the best of each group of duplicates,
        /// as Apple Photos' Merge keeps the best one; the Trash button then
        /// moves them to Recently Deleted, where they can be restored
        pub(super) fn select_extra_copies(&self) {
            let extra: HashSet<PathBuf> = self
                .duplicates
                .borrow()
                .iter()
                .flat_map(|group| {
                    let best = best_copy(group);
                    group.iter().filter(move |item| item.path != best).map(|item| item.path.clone())
                })
                .collect();
            if extra.is_empty() {
                return;
            }
            if !self.select_button.is_active() {
                self.select_button.set_active(true);
            }
            if let Some(list) = self.list.borrow().as_ref() {
                for_each_tile(list.upcast_ref(), &mut |tile| {
                    if extra.contains(Path::new(tile.widget_name().as_str())) {
                        tile.add_css_class("selected");
                    }
                });
            }
            let bytes: u64 = extra
                .iter()
                .filter_map(|path| std::fs::metadata(path).ok())
                .map(|metadata| metadata.len())
                .sum();
            self.selection.borrow_mut().extend(extra);
            self.update_selection_title();
            self.toast(&gettext_f(
                "Moving these to the trash frees {}",
                [glib::format_size(bytes).to_string()],
            ));
        }

        /// Selects everything shown
        pub(super) fn select_all(&self) {
            if !self.select_button.is_active() {
                self.select_button.set_active(true);
            }
            let shown = self.shown();
            self.selection.borrow_mut().extend(shown.iter().map(|item| item.path.clone()));
            if let Some(list) = self.list.borrow().as_ref() {
                for_each_tile(list.upcast_ref(), &mut |tile| tile.add_css_class("selected"));
            }
            self.update_selection_title();
        }

        fn update_selection_title(&self) {
            let count = self.selection.borrow().len();
            if let Some(actions) = self.actions.borrow().as_ref() {
                for name in [
                    "copy",
                    "trash",
                    "favorite",
                    "archive",
                    "hide",
                    "restore",
                    "delete-forever",
                    "rotate",
                    "rename",
                    "export",
                ] {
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

        /// The selected files, without the cloud photos: only their downloads
        /// are here, which are neither deleted nor changed. Says so when
        /// there are no others.
        fn selected_here(&self) -> Vec<PathBuf> {
            let selected = self.selection.borrow().clone();
            let here: Vec<PathBuf> = selected.iter().filter(|path| !crate::cloud::is_remote(path)).cloned().collect();
            if here.is_empty() && !selected.is_empty() {
                self.toast(&gettext("Cloud photos are changed and deleted on their server"));
            }
            here
        }

        /// `paths` once all are on this computer: cloud photos are downloaded
        /// first, and those that could not be are left out
        async fn downloaded(&self, paths: Vec<PathBuf>) -> Vec<PathBuf> {
            if paths.iter().any(|path| crate::cloud::is_missing(path)) {
                self.toast(&gettext("Downloading…"));
            }
            let mut here = Vec::new();
            let mut problem = None;
            for path in paths {
                if crate::cloud::is_missing(&path)
                    && let Err(err) = crate::cloud::fetch(&path).await
                {
                    tracing::warn!("Could not download {}: {err}", path.display());
                    problem = Some(err);
                    continue;
                }
                here.push(path);
            }
            if let Some(err) = problem {
                self.toast(&gettext("Could not download: {}").replacen("{}", &err, 1));
            }
            here
        }

        /// Puts the selected files on the clipboard, to paste in a folder
        fn copy_selection(&self) {
            let paths: Vec<PathBuf> = self.selection.borrow().iter().cloned().collect();
            let obj = self.obj();
            glib::spawn_future_local(glib::clone!(
                #[weak]
                obj,
                async move {
                    let imp = obj.imp();
                    let files: Vec<gio::File> =
                        imp.downloaded(paths).await.iter().map(gio::File::for_path).collect();
                    if files.is_empty() {
                        return;
                    }
                    obj.clipboard().set(&gdk::FileList::from_array(&files));
                    imp.toast(&ngettext("Copied {} item", "Copied {} items", files.len() as u32));
                }
            ));
        }

        fn trash_selection(&self) {
            let files: Vec<gio::File> = self.selected_here().iter().map(gio::File::for_path).collect();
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

        /// Moves the selected files into `album`; cloud photos are copied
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
                    let imp = obj.imp();
                    let paths = imp.downloaded(paths).await;
                    let (moves, copied) = gio::spawn_blocking(move || {
                        let (cloud, here): (Vec<PathBuf>, Vec<PathBuf>) =
                            paths.into_iter().partition(|path| crate::cloud::is_remote(path));
                        let moves: Vec<(PathBuf, PathBuf)> = here
                            .into_iter()
                            .filter_map(|path| move_into(&path, &target).ok().map(|new| (path, new)))
                            .collect();
                        (moves, cloud.iter().filter(|path| copy_into(path, &target).is_ok()).count())
                    })
                    .await
                    .unwrap_or_default();
                    let moved = moves.len() + copied;
                    imp.follow_moves(&moves);
                    imp.leave_selection();
                    imp.toast(
                        &ngettext("Moved {} item to {}", "Moved {} items to {}", moved as u32)
                            .replacen("{}", &file_name(&album), 1),
                    );
                    obj.rescan();
                }
            ));
        }

        /// Favourites, the other lists and album covers follow moved files
        fn follow_moves(&self, moves: &[(PathBuf, PathBuf)]) {
            for (list, name) in [
                (&self.favorites, "favorites"),
                (&self.archived, "archive"),
                (&self.hidden, "hidden"),
            ] {
                let mut list = list.borrow_mut();
                let mut changed = false;
                for (old, new) in moves {
                    if old != new && list.remove(old) {
                        list.insert(new.clone());
                        changed = true;
                    }
                }
                if changed {
                    library::save_marked(name, &list);
                }
            }
            let mut covers = library::covers();
            let mut changed = false;
            for photo in covers.values_mut() {
                if let Some((_, new)) = moves.iter().find(|(old, _)| old == photo) {
                    *photo = new.clone();
                    changed = true;
                }
            }
            if changed {
                library::save_covers(&covers);
            }
        }

        /// Adds the selection to the list `name`, archive or hidden, or
        /// takes it out when all of it is in already
        fn toggle_marked(&self, name: &str) {
            let selected: Vec<PathBuf> = self.selection.borrow().iter().cloned().collect();
            let list = if name == "archive" { &self.archived } else { &self.hidden };
            let all = selected.iter().all(|path| list.borrow().contains(path));
            {
                let mut list = list.borrow_mut();
                for path in selected {
                    if all {
                        list.remove(&path);
                    } else {
                        list.insert(path);
                    }
                }
                library::save_marked(name, &list);
            }
            self.leave_selection();
            self.fill_sidebar();
            self.refresh();
        }

        fn copy_selection_to(&self, album: PathBuf) {
            let paths: Vec<PathBuf> = self.selection.borrow().iter().cloned().collect();
            let obj = self.obj();
            glib::spawn_future_local(glib::clone!(
                #[weak]
                obj,
                async move {
                    let target = album.clone();
                    let imp = obj.imp();
                    let paths = imp.downloaded(paths).await;
                    let copied = gio::spawn_blocking(move || {
                        paths.iter().filter(|path| copy_into(path, &target).is_ok()).count()
                    })
                    .await
                    .unwrap_or(0);
                    imp.leave_selection();
                    imp.toast(
                        &ngettext("Copied {} item to {}", "Copied {} items to {}", copied as u32)
                            .replacen("{}", &file_name(&album), 1),
                    );
                    obj.rescan();
                }
            ));
        }

        /// Puts the selected trashed files back where they were
        fn restore_selection(&self) {
            let selected = self.selection.borrow().clone();
            let trashed: Vec<library::Trashed> = self
                .trash
                .borrow()
                .iter()
                .filter(|x| selected.contains(&x.item.path))
                .cloned()
                .collect();
            let mut restored = 0;
            for trashed in &trashed {
                if let Some(dir) = trashed.original.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                if !trashed.original.exists()
                    && std::fs::rename(&trashed.item.path, &trashed.original).is_ok()
                {
                    let _ = std::fs::remove_file(&trashed.info);
                    restored += 1;
                }
            }
            self.toast(&ngettext("Restored {} item", "Restored {} items", restored)
                .replace("{}", &restored.to_string()));
            self.leave_selection();
            self.obj().rescan();
            self.show_source(Source::Trash);
        }

        /// Asks, then deletes the selected trashed files for good
        fn delete_selection_forever(&self) {
            let count = self.selection.borrow().len();
            let obj = self.obj();
            let dialog = adw::AlertDialog::new(
                Some(&ngettext("Delete {} Item Permanently?", "Delete {} Items Permanently?", count as u32)
                    .replace("{}", &count.to_string())),
                Some(&gettext("They cannot be restored.")),
            );
            dialog.add_response("cancel", &gettext("_Cancel"));
            dialog.add_response("delete", &gettext("_Delete"));
            dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
            dialog.set_close_response("cancel");
            dialog.connect_response(
                Some("delete"),
                glib::clone!(
                    #[weak]
                    obj,
                    move |_, _| {
                        let imp = obj.imp();
                        let selected = imp.selection.borrow().clone();
                        for trashed in imp.trash.borrow().iter().filter(|x| selected.contains(&x.item.path)) {
                            if std::fs::remove_file(&trashed.item.path).is_ok() {
                                let _ = std::fs::remove_file(&trashed.info);
                                // Gone for good: its kept original goes too
                                library::forget_original(&trashed.original);
                            }
                        }
                        imp.leave_selection();
                        imp.show_source(Source::Trash);
                    }
                ),
            );
            dialog.present(Some(&*obj));
        }

        fn selected_photos(&self) -> Vec<PathBuf> {
            let items = self.items.borrow().clone();
            let selected = self.selection.borrow();
            items
                .iter()
                .filter(|item| !item.video && selected.contains(&item.path))
                .map(|item| item.path.clone())
                .collect()
        }

        /// Turns the selected photos a quarter turn, keeping their format
        fn rotate_selection(&self, right: bool) {
            let here = self.selected_here();
            let paths: Vec<PathBuf> = self.selected_photos().into_iter().filter(|path| here.contains(path)).collect();
            if paths.is_empty() {
                return;
            }
            let obj = self.obj();
            glib::spawn_future_local(glib::clone!(
                #[weak]
                obj,
                async move {
                    let rotation = if right {
                        gufo::common::orientation::Rotation::_270
                    } else {
                        gufo::common::orientation::Rotation::_90
                    };
                    let mut done = 0;
                    for path in &paths {
                        let operations = glycin::Operations::new(vec![glycin::Operation::Rotate(rotation)]);
                        let Ok(bytes) = crate::editing::render::render(
                            gio::File::for_path(path),
                            Some(operations),
                            Default::default(),
                            None,
                            &gio::Cancellable::new(),
                        )
                        .await
                        else {
                            continue;
                        };
                        let temp = path.with_extension("blick-rotate");
                        if std::fs::write(&temp, bytes).is_ok() && std::fs::rename(&temp, path).is_ok() {
                            Thumbnails::shared().forget(path);
                            done += 1;
                        }
                    }
                    let imp = obj.imp();
                    imp.leave_selection();
                    imp.toast(&ngettext("Rotated {} photo", "Rotated {} photos", done)
                        .replace("{}", &done.to_string()));
                    imp.fill_rows();
                    obj.rescan();
                }
            ));
        }

        /// Renames the selection to one name, numbered in date order
        fn rename_selection(&self) {
            let obj = self.obj();
            let items = self.items.borrow().clone();
            let selected: HashSet<PathBuf> = self.selected_here().into_iter().collect();
            if selected.is_empty() {
                return;
            }
            let mut paths: Vec<(i64, PathBuf)> = items
                .iter()
                .filter(|item| selected.contains(&item.path))
                .map(|item| (item.date, item.path.clone()))
                .collect();
            paths.sort();
            let entry = gtk::Entry::new();
            entry.set_activates_default(true);
            if let [(_, path)] = paths.as_slice() {
                entry.set_text(&path.file_stem().unwrap_or_default().to_string_lossy());
            } else {
                entry.set_placeholder_text(Some(&gettext("Name, numbered from 1")));
            }
            let dialog = adw::AlertDialog::new(
                Some(&ngettext("Rename {} Item", "Rename {} Items", paths.len() as u32)
                    .replace("{}", &paths.len().to_string())),
                None,
            );
            dialog.add_response("cancel", &gettext("_Cancel"));
            dialog.add_response("rename", &gettext("_Rename"));
            dialog.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
            dialog.set_default_response(Some("rename"));
            dialog.set_close_response("cancel");
            dialog.set_extra_child(Some(&entry));
            dialog.connect_response(
                Some("rename"),
                glib::clone!(
                    #[weak]
                    obj,
                    #[weak]
                    entry,
                    move |_, _| {
                        let name = entry.text().trim().to_string();
                        if name.is_empty() || name.contains('/') {
                            return;
                        }
                        let imp = obj.imp();
                        let single = paths.len() == 1;
                        for (n, (_, path)) in paths.iter().enumerate() {
                            let extension = path
                                .extension()
                                .map(|x| format!(".{}", x.to_string_lossy()))
                                .unwrap_or_default();
                            let new_name = if single {
                                format!("{name}{extension}")
                            } else {
                                format!("{name} {}{extension}", n + 1)
                            };
                            let Some(dir) = path.parent() else {
                                continue;
                            };
                            let target = free_target(Path::new(&new_name), dir);
                            if std::fs::rename(path, &target).is_ok() {
                                // Favourites and the rest follow the new name
                                for (list, name) in [
                                    (&imp.favorites, "favorites"),
                                    (&imp.archived, "archive"),
                                    (&imp.hidden, "hidden"),
                                ] {
                                    let mut list = list.borrow_mut();
                                    if list.remove(path) {
                                        list.insert(target.clone());
                                        library::save_marked(name, &list);
                                    }
                                }
                            }
                        }
                        imp.leave_selection();
                        obj.rescan();
                    }
                ),
            );
            dialog.present(Some(&*obj));
        }

        /// Sends the selected photos and videos to the cloud account `id`
        fn upload_selection(&self, id: &str) {
            let Some(account) = crate::cloud::upload_accounts().into_iter().find(|account| account.id == id) else {
                return;
            };
            let paths: Vec<PathBuf> = self
                .selection
                .borrow()
                .iter()
                .filter(|path| !crate::cloud::is_remote(path))
                .cloned()
                .collect();
            self.leave_selection();
            if paths.is_empty() {
                self.toast(&gettext("These are on the server already"));
                return;
            }
            let service = account.service.name();
            self.toast(
                &ngettext("Uploading {} file to {}…", "Uploading {} files to {}…", paths.len() as u32)
                    .replacen("{}", service, 1),
            );
            glib::spawn_future_local(glib::clone!(
                #[weak(rename_to = imp)]
                self,
                async move {
                    let total = paths.len();
                    let mut sent = 0;
                    let mut problem = None;
                    for path in paths {
                        match crate::cloud::upload(&account, &path, Some(thumbnail_file(&path))).await {
                            Ok(_) => sent += 1,
                            Err(err) => {
                                tracing::warn!("Could not upload {}: {err}", path.display());
                                problem = Some(err);
                            }
                        }
                    }
                    let text = match problem {
                        Some(err) if sent == 0 => gettext("Could not upload: {}").replace("{}", &err),
                        Some(err) => gettext("Uploaded {} of {}: {}")
                            .replacen("{}", &sent.to_string(), 1)
                            .replacen("{}", &total.to_string(), 1)
                            .replacen("{}", &err, 1),
                        None => ngettext("Uploaded {} file to {}", "Uploaded {} files to {}", sent as u32)
                            .replacen("{}", service, 1),
                    };
                    imp.toast(&text);
                    if sent > 0 {
                        crate::cloud::refresh();
                    }
                }
            ));
        }

        /// Cloud photos that are copies of photos on this computer, by the
        /// same name taken at the same time, and the other way round
        fn copies(&self) -> (Rc<HashMap<PathBuf, PathBuf>>, Rc<HashMap<PathBuf, PathBuf>>) {
            let items = self.items.borrow().clone();
            if let Some((known, copies, originals)) = self.copies.borrow().as_ref() {
                if Rc::ptr_eq(known, &items) {
                    return (copies.clone(), originals.clone());
                }
            }
            let key = |path: &Path| path.file_name().map(|name| name.to_string_lossy().to_lowercase());
            let mut local: HashMap<String, Vec<(i64, &Path)>> = HashMap::new();
            for item in items.iter().filter(|item| !crate::cloud::is_remote(&item.path)) {
                if let Some(name) = key(&item.path) {
                    local.entry(name).or_default().push((item.date, &item.path));
                }
            }
            let mut copies = HashMap::new();
            let mut originals = HashMap::new();
            // What Blick sent to each account, which may date it otherwise
            let mut uploaded: HashMap<String, HashMap<PathBuf, i64>> = HashMap::new();
            if !local.is_empty() {
                for item in items.iter().filter(|item| crate::cloud::is_remote(&item.path)) {
                    let account = crate::cloud::account_of(&item.path).unwrap_or_default();
                    let sent = uploaded.entry(account.clone()).or_insert_with(|| crate::cloud::uploaded(&account));
                    let found = key(&item.path).and_then(|name| local.get(&name)).and_then(|dates| {
                        dates.iter().find(|(date, path)| {
                            // The same moment, or one a time zone apart
                            let apart = (date - item.date).abs();
                            // or dated by the server when Blick sent it
                            let sent_then = sent.get(*path).is_some_and(|when| (when - item.date).abs() <= 2 * 86400);
                            apart <= 60 || (apart <= 15 * 3600 && (apart + 60) % 900 <= 120) || sent_then
                        })
                    });
                    if let Some((_, original)) = found {
                        copies.insert(item.path.clone(), original.to_path_buf());
                        originals.insert(original.to_path_buf(), item.path.clone());
                    }
                }
            }
            let (copies, originals) = (Rc::new(copies), Rc::new(originals));
            self.copies.replace(Some((items, copies.clone(), originals.clone())));
            (copies, originals)
        }

        /// Saves copies of the selected photos, smaller if wanted, to a folder
        fn export_selection(&self) {
            let paths = self.selected_photos();
            if paths.is_empty() {
                return;
            }
            let obj = self.obj();
            let sizes = gtk::DropDown::from_strings(&[
                &gettext("Original Size"),
                &gettext("Large (2560 pixels)"),
                &gettext("Medium (1280 pixels)"),
                &gettext("Small (640 pixels)"),
            ]);
            let dialog = adw::AlertDialog::new(
                Some(&ngettext("Export {} Photo", "Export {} Photos", paths.len() as u32)
                    .replace("{}", &paths.len().to_string())),
                Some(&gettext("Copies are saved to a folder you choose")),
            );
            dialog.set_extra_child(Some(&sizes));
            dialog.add_response("cancel", &gettext("_Cancel"));
            dialog.add_response("export", &gettext("_Choose Folder…"));
            dialog.set_response_appearance("export", adw::ResponseAppearance::Suggested);
            dialog.set_default_response(Some("export"));
            dialog.set_close_response("cancel");
            dialog.connect_response(
                Some("export"),
                glib::clone!(
                    #[weak]
                    obj,
                    #[weak]
                    sizes,
                    move |_, _| {
                        let longest = [None, Some(2560.), Some(1280.), Some(640.)]
                            .get(sizes.selected() as usize)
                            .copied()
                            .flatten();
                        let chooser = gtk::FileDialog::new();
                        let window = obj.root().and_downcast::<gtk::Window>();
                        let paths = paths.clone();
                        chooser.select_folder(
                            window.as_ref(),
                            gio::Cancellable::NONE,
                            glib::clone!(
                                #[weak]
                                obj,
                                move |result| {
                                    let Some(folder) = result.ok().and_then(|x| x.path()) else {
                                        return;
                                    };
                                    glib::spawn_future_local(glib::clone!(
                                        #[weak]
                                        obj,
                                        async move {
                                            let imp = obj.imp();
                                            let paths = imp.downloaded(paths).await;
                                            let done = export(&paths, &folder, longest).await;
                                            imp.leave_selection();
                                            imp.toast(
                                                &ngettext("Exported {} photo", "Exported {} photos", done)
                                                    .replace("{}", &done.to_string()),
                                            );
                                        }
                                    ));
                                }
                            ),
                        );
                    }
                ),
            );
            dialog.present(Some(&*obj));
        }

        /// Asks for photos and videos and copies them into the album shown
        fn add_to_album(&self) {
            let Some(Source::Album(album)) = self.source.borrow().clone() else {
                return;
            };
            let filter = gtk::FileFilter::new();
            filter.set_name(Some(&gettext("Photos and Videos")));
            filter.add_mime_type("image/*");
            filter.add_mime_type("video/*");
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            let chooser = gtk::FileDialog::new();
            chooser.set_title(&gettext("Add Photos"));
            chooser.set_filters(Some(&filters));
            if let Some(pictures) = glib::user_special_dir(glib::UserDirectory::Pictures) {
                chooser.set_initial_folder(Some(&gio::File::for_path(pictures)));
            }
            let obj = self.obj();
            let window = obj.root().and_downcast::<gtk::Window>();
            chooser.open_multiple(
                window.as_ref(),
                gio::Cancellable::NONE,
                glib::clone!(
                    #[weak]
                    obj,
                    move |result| {
                        let Ok(files) = result else {
                            return;
                        };
                        let paths: Vec<PathBuf> = (0..files.n_items())
                            .filter_map(|i| files.item(i).and_downcast::<gio::File>())
                            .filter_map(|file| file.path())
                            .collect();
                        let album = album.clone();
                        glib::spawn_future_local(glib::clone!(
                            #[weak]
                            obj,
                            async move {
                                let target = album.clone();
                                let added = gio::spawn_blocking(move || {
                                    paths
                                        .iter()
                                        .filter(|path| path.parent() != Some(target.as_path()))
                                        .filter(|path| copy_into(path, &target).is_ok())
                                        .count()
                                })
                                .await
                                .unwrap_or(0);
                                obj.imp().toast(
                                    &ngettext("Added {} item to {}", "Added {} items to {}", added as u32)
                                        .replacen("{}", &file_name(&album), 1),
                                );
                                obj.rescan();
                            }
                        ));
                    }
                ),
            );
        }

        /// Copies what is new on the camera, phone or card into the library
        fn import_device(&self) {
            let Some(Source::Device(root)) = self.source.borrow().clone() else {
                return;
            };
            let known: HashSet<(String, u64)> = self
                .items
                .borrow()
                .iter()
                .filter_map(|item| {
                    let size = std::fs::metadata(&item.path).ok()?.len();
                    Some((file_name(&item.path), size))
                })
                .collect();
            let new: Vec<PathBuf> = self
                .device_items
                .borrow()
                .get(&root)
                .map(|items| {
                    items
                        .iter()
                        .filter(|item| {
                            let size = std::fs::metadata(&item.path).map_or(0, |m| m.len());
                            !known.contains(&(file_name(&item.path), size))
                        })
                        .map(|item| item.path.clone())
                        .collect()
                })
                .unwrap_or_default();
            if new.is_empty() {
                self.toast(&gettext("Everything on this device is imported already"));
                return;
            }
            let Some(library_root) = library::roots().into_iter().next() else {
                return;
            };
            let obj = self.obj();
            let remove = gtk::CheckButton::with_label(&gettext("Delete from the device after importing"));
            let dialog = adw::AlertDialog::new(
                Some(&ngettext("Import {} New Item?", "Import {} New Items?", new.len() as u32)
                    .replace("{}", &new.len().to_string())),
                Some(&gettext("They are copied into a new folder in your library")),
            );
            dialog.set_extra_child(Some(&remove));
            dialog.add_response("cancel", &gettext("_Cancel"));
            dialog.add_response("import", &gettext("_Import"));
            dialog.set_response_appearance("import", adw::ResponseAppearance::Suggested);
            dialog.set_default_response(Some("import"));
            dialog.set_close_response("cancel");
            dialog.connect_response(
                Some("import"),
                glib::clone!(
                    #[weak]
                    obj,
                    #[weak]
                    remove,
                    move |_, _| {
                        let remove = remove.is_active();
                        let today = glib::DateTime::now_local()
                            .ok()
                            .and_then(|now| now.format("%Y-%m-%d").ok())
                            .map(|x| x.to_string())
                            .unwrap_or_default();
                        let target = library_root.join(gettext("Imported")).join(today);
                        let new = new.clone();
                        obj.imp().toast(&gettext("Importing…"));
                        glib::spawn_future_local(glib::clone!(
                            #[weak]
                            obj,
                            async move {
                                let done = gio::spawn_blocking(move || {
                                    let _ = std::fs::create_dir_all(&target);
                                    new.iter()
                                        .filter(|path| {
                                            let copied = copy_into(path, &target).is_ok();
                                            if copied && remove {
                                                let _ = std::fs::remove_file(path);
                                            }
                                            copied
                                        })
                                        .count()
                                })
                                .await
                                .unwrap_or(0);
                                let imp = obj.imp();
                                imp.toast(&ngettext("Imported {} item", "Imported {} items", done as u32)
                                    .replace("{}", &done.to_string()));
                                imp.device_items.borrow_mut().clear();
                                obj.rescan();
                            }
                        ));
                    }
                ),
            );
            dialog.present(Some(&*obj));
        }

        /// Asks for the passcode of Hidden, or for a new one the first time
        fn unlock_hidden(&self) {
            let obj = self.obj();
            let stored = settings().string("hidden-passcode").to_string();
            let first = stored.is_empty();
            let entry = gtk::PasswordEntry::new();
            entry.set_show_peek_icon(true);
            entry.set_activates_default(true);
            let repeat = gtk::PasswordEntry::new();
            repeat.set_activates_default(true);
            let fields = gtk::Box::new(gtk::Orientation::Vertical, 6);
            fields.append(&entry);
            let dialog = if first {
                repeat.set_placeholder_text(Some(&gettext("Repeat Passcode")));
                entry.set_placeholder_text(Some(&gettext("New Passcode")));
                fields.append(&repeat);
                adw::AlertDialog::new(
                    Some(&gettext("Set a Passcode")),
                    Some(&gettext("Hidden photos and videos open only with this passcode")),
                )
            } else {
                entry.set_placeholder_text(Some(&gettext("Passcode")));
                adw::AlertDialog::new(Some(&gettext("Hidden Is Locked")), None)
            };
            dialog.set_extra_child(Some(&fields));
            dialog.add_response("cancel", &gettext("_Cancel"));
            dialog.add_response("unlock", &if first { gettext("_Set") } else { gettext("_Unlock") });
            dialog.set_response_appearance("unlock", adw::ResponseAppearance::Suggested);
            dialog.set_default_response(Some("unlock"));
            dialog.set_close_response("cancel");
            dialog.connect_response(
                Some("unlock"),
                glib::clone!(
                    #[weak]
                    obj,
                    #[weak]
                    entry,
                    #[weak]
                    repeat,
                    move |_, _| {
                        let imp = obj.imp();
                        let code = entry.text().to_string();
                        if first {
                            if code.is_empty() || code != repeat.text().as_str() {
                                imp.toast(&gettext("The passcodes do not match"));
                                return;
                            }
                            let salt = glib::uuid_string_random().to_string();
                            let _ = settings()
                                .set_string("hidden-passcode", &format!("{salt}:{}", hash_code(&salt, &code)));
                        } else if !check_code(&stored, &code) {
                            imp.toast(&gettext("Wrong passcode"));
                            return;
                        }
                        imp.hidden_unlocked.set(true);
                        imp.show_source(Source::Hidden);
                        imp.fill_sidebar();
                    }
                ),
            );
            dialog.present(Some(&*obj));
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
                        let Some(root) = library::album_parent() else {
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
            let hidden = self.hidden.borrow().clone();
            let covers = library::covers();
            let mut albums: Vec<(PathBuf, Vec<&Item>)> = library::albums()
                .into_iter()
                .map(|album| {
                    let inside = items
                        .iter()
                        .filter(|item| {
                            item.path.starts_with(&album)
                                && !hidden.contains(&item.path)
                                && !crate::comic::is_comic(&item.path)
                        })
                        .collect();
                    (album, inside)
                })
                .collect();
            match settings().string("album-sort").as_str() {
                "newest" => albums.sort_by_key(|(_, inside)| {
                    std::cmp::Reverse(inside.first().map_or(0, |item| item.date))
                }),
                "count" => albums.sort_by_key(|(_, inside)| std::cmp::Reverse(inside.len())),
                _ => {}
            }
            for (album, inside) in albums {
                // Albums without photos stay out of sight, unless they are
                // albums made in Pictures, such as a new one still to fill
                let own = album.parent() == library::album_parent().as_deref();
                if inside.is_empty() && !own {
                    continue;
                }
                // Folders of a show's episodes or of films are in TV Shows
                // and Movies, not among the albums
                if !inside.is_empty()
                    && inside
                        .iter()
                        .all(|item| library::episode(&item.path).is_some() || library::is_movie(item))
                {
                    continue;
                }
                let cover = covers
                    .get(&album)
                    .and_then(|path| inside.iter().find(|item| &item.path == path))
                    .or(inside.first())
                    .copied();
                let card = self.cover_card(cover, &file_name(&album), &count_text(inside.iter().copied()), 184);
                let target = album.clone();
                on_click(&card, glib::clone!(
                    #[weak]
                    obj,
                    move || obj.imp().show_source_from(Source::Album(target.clone()), Source::Albums)
                ));
                let drag = gtk::DragSource::new();
                drag.set_actions(gdk::DragAction::COPY);
                drag.set_content(Some(&gdk::ContentProvider::for_value(
                    &album.to_string_lossy().to_string().to_value(),
                )));
                card.add_controller(drag);
                // Selected photos dropped on the album go into it
                let drop = gtk::DropTarget::new(String::static_type(), gdk::DragAction::COPY);
                let target = album.clone();
                drop.connect_drop(glib::clone!(
                    #[weak]
                    obj,
                    #[upgrade_or]
                    false,
                    move |_, value, _, _| {
                        if value.get::<String>().is_ok_and(|text| text.starts_with(ITEMS_PREFIX)) {
                            obj.imp().move_selection(target.clone());
                            return true;
                        }
                        false
                    }
                ));
                card.add_controller(drop);
                // Rename or delete from its menu, only for albums made in
                // Pictures, never for folders like Documents or Downloads
                let own = album.parent().is_some_and(|parent| {
                    library::album_parent().as_deref() == Some(parent)
                        || (!library::roots().contains(&glib::home_dir())
                            && library::roots().iter().any(|root| root == parent))
                });
                if !own {
                    self.albums.append(&card);
                    continue;
                }
                let menu = gio::Menu::new();
                let name = album.to_string_lossy().to_variant();
                menu.append(
                    Some(&gettext("_Rename…")),
                    Some(&gio::Action::print_detailed_name("gallery.rename-album", Some(&name))),
                );
                menu.append(
                    Some(&gettext("_Delete Album")),
                    Some(&gio::Action::print_detailed_name("gallery.delete-album", Some(&name))),
                );
                let popover = gtk::PopoverMenu::from_model(Some(&menu));
                popover.set_parent(&card);
                popover.set_has_arrow(false);
                let click = gtk::GestureClick::new();
                click.set_button(gdk::BUTTON_SECONDARY);
                click.connect_pressed(move |_, _, x, y| {
                    popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                    popover.popup();
                });
                card.add_controller(click);
                card.set_tooltip_text(Some(&gettext("Drag to the sidebar to pin it")));
                self.albums.append(&card);
            }
        }

        fn rename_album(&self, album: PathBuf) {
            let obj = self.obj();
            let entry = gtk::Entry::new();
            entry.set_text(&file_name(&album));
            entry.set_activates_default(true);
            let dialog = adw::AlertDialog::new(Some(&gettext("Rename Album")), None);
            dialog.add_response("cancel", &gettext("_Cancel"));
            dialog.add_response("rename", &gettext("_Rename"));
            dialog.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
            dialog.set_default_response(Some("rename"));
            dialog.set_close_response("cancel");
            dialog.set_extra_child(Some(&entry));
            dialog.connect_response(
                Some("rename"),
                glib::clone!(
                    #[weak]
                    obj,
                    #[weak]
                    entry,
                    move |_, _| {
                        let name = entry.text();
                        let name = name.trim();
                        if name.is_empty() || name.contains('/') || name.starts_with('.') {
                            return;
                        }
                        let Some(parent) = album.parent() else {
                            return;
                        };
                        let target = parent.join(name);
                        let imp = obj.imp();
                        if target.exists() || std::fs::rename(&album, &target).is_err() {
                            imp.toast(&gettext("Could not rename the album"));
                            return;
                        }
                        // Favourites, covers and pins follow the new name
                        let moves: Vec<(PathBuf, PathBuf)> = imp
                            .items
                            .borrow()
                            .iter()
                            .filter_map(|item| {
                                let rest = item.path.strip_prefix(&album).ok()?;
                                Some((item.path.clone(), target.join(rest)))
                            })
                            .collect();
                        imp.follow_moves(&moves);
                        let old = album.to_string_lossy().to_string();
                        if settings().strv("pinned-albums").iter().any(|x| x.as_str() == old) {
                            imp.pin(&old, false);
                            imp.pin(&target.to_string_lossy(), true);
                        }
                        obj.rescan();
                        imp.fill_albums();
                    }
                ),
            );
            dialog.present(Some(&*obj));
        }

        /// Asks, then moves the album and everything in it to the trash
        fn delete_album(&self, album: PathBuf) {
            let obj = self.obj();
            let dialog = adw::AlertDialog::new(
                Some(&gettext("Delete Album?")),
                Some(&gettext("The album's folder and everything in it go to the trash")),
            );
            dialog.add_response("cancel", &gettext("_Cancel"));
            dialog.add_response("delete", &gettext("_Delete"));
            dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
            dialog.set_close_response("cancel");
            dialog.connect_response(
                Some("delete"),
                glib::clone!(
                    #[weak]
                    obj,
                    move |_, _| {
                        let file = gio::File::for_path(&album);
                        glib::spawn_future_local(glib::clone!(
                            #[weak]
                            obj,
                            #[strong]
                            album,
                            async move {
                                let imp = obj.imp();
                                if file.trash_future(glib::Priority::DEFAULT).await.is_err() {
                                    imp.toast(&gettext("Could not delete the album"));
                                    return;
                                }
                                imp.pin(&album.to_string_lossy(), false);
                                obj.rescan();
                                imp.fill_albums();
                            }
                        ));
                    }
                ),
            );
            dialog.present(Some(&*obj));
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
            map.add_css_class("gallery-map");
            // The tiles darken with the app, so the photos on the map stand
            // out instead of the map
            if let Some(inner) = map.map() {
                let mut child = inner.first_child();
                while let Some(widget) = child {
                    if widget.is::<shumate::MapLayer>() {
                        widget.add_css_class("map-tiles");
                    }
                    child = widget.next_sibling();
                }
            }
            let style = adw::StyleManager::default();
            if style.is_dark() {
                map.add_css_class("dark-map");
            }
            style.connect_dark_notify(glib::clone!(
                #[weak]
                map,
                move |style| {
                    if style.is_dark() {
                        map.add_css_class("dark-map");
                    } else {
                        map.remove_css_class("dark-map");
                    }
                }
            ));
            // One unit, the one people there use
            if let Some(scale) = map.scale() {
                let imperial = ["LC_ALL", "LC_MEASUREMENT", "LANG"]
                    .iter()
                    .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()))
                    .is_some_and(|locale| ["_US", "_LR", "_MM"].iter().any(|x| locale.contains(x)));
                scale.set_unit(if imperial {
                    shumate::Unit::Imperial
                } else {
                    shumate::Unit::Metric
                });
            }
            let viewport = map.viewport().expect("map has a viewport");
            let layer = shumate::MarkerLayer::new(&viewport);
            map.add_overlay_layer(&layer);
            viewport.set_zoom_level(3.);
            // Never zoomed out past one world: below the zoom where the
            // world covers the map, it shows several times over
            map.add_tick_callback(|map, _| {
                if let Some(viewport) = map.viewport() {
                    let tile = map
                        .map_source()
                        .map_or(256., |source| source.tile_size() as f64)
                        .max(1.);
                    let side = map.width().max(map.height()).max(1) as f64;
                    let min = (side / tile).log2().ceil().max(0.) as u32;
                    if viewport.min_zoom_level() != min {
                        viewport.set_min_zoom_level(min);
                        if viewport.zoom_level() < min as f64 {
                            viewport.set_zoom_level(min as f64);
                        }
                    }
                }
                glib::ControlFlow::Continue
            });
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
                    move || obj.imp().show_source_from(Source::Area { row, column, cell }, Source::Map)
                ));
                let marker = shumate::Marker::new();
                marker.set_child(Some(&marker_box));
                marker.set_location(lat, lon);
                layer.add_marker(&marker);
            }
        }

        /// Cards for the towns photos were taken in, the most photos first;
        /// the towns are looked up once, away from the main thread
        fn fill_places(&self) {
            self.places.remove_all();
            let obj = self.obj();
            let items = self.shown();
            let missing: Vec<(PathBuf, (f64, f64))> = items
                .iter()
                .filter(|item| !self.place_names.borrow().contains_key(&item.path))
                .filter_map(|item| Some((item.path.clone(), item.location?)))
                .collect();
            if !missing.is_empty() {
                glib::spawn_future_local(glib::clone!(
                    #[weak]
                    obj,
                    async move {
                        let found = gio::spawn_blocking(move || {
                            missing
                                .into_iter()
                                .map(|(path, location)| {
                                    let name = library::place_name(location).unwrap_or_else(|| {
                                        format!("{:.1}°, {:.1}°", location.0, location.1)
                                    });
                                    (path, name)
                                })
                                .collect::<Vec<_>>()
                        })
                        .await
                        .unwrap_or_default();
                        let imp = obj.imp();
                        imp.place_names.borrow_mut().extend(found);
                        if imp.source.borrow().as_ref() == Some(&Source::Places) {
                            imp.fill_places();
                        }
                    }
                ));
                return;
            }
            let mut places: HashMap<String, Vec<&Item>> = HashMap::new();
            for item in items.iter() {
                if let Some(name) = self.place_names.borrow().get(&item.path) {
                    places.entry(name.clone()).or_default().push(item);
                }
            }
            let mut places: Vec<(String, Vec<&Item>)> = places.into_iter().collect();
            places.sort_by_key(|(_, list)| std::cmp::Reverse(list.len()));
            for (name, list) in places {
                // The town as the title; its country and count under it
                let (town, country) = match name.split_once(", ") {
                    Some((town, country)) => (town.to_owned(), Some(country.to_owned())),
                    None => (name.clone(), None),
                };
                let count = count_text(list.iter().copied());
                let caption = match country {
                    // Translators: A country and a count, such as "France · 3 photos"
                    Some(country) => gettext_f("{} · {}", [country, count]),
                    None => count,
                };
                let card = self.card(Some(list[0]), &town, &caption, 184);
                on_click(&card, glib::clone!(
                    #[weak]
                    obj,
                    move || obj.imp().show_source_from(Source::Place(name.clone()), Source::Places)
                ));
                self.places.append(&card);
            }
        }

        /// Posters of the films, or of the shows with their episodes
        fn fill_posters(&self) {
            self.posters.remove_all();
            let source = self.source.borrow().clone();
            let shown = self.shown();
            // Title, a video of it, whether it is a show
            let mut entries: Vec<(String, PathBuf, Option<u32>, bool)> = Vec::new();
            if source == Some(Source::Shows) {
                let mut shows: Vec<(String, &Item)> = Vec::new();
                for item in shown.iter() {
                    if let Some(episode) = library::episode(&item.path)
                        && !shows.iter().any(|(show, _)| *show == episode.show)
                    {
                        shows.push((episode.show, item));
                    }
                }
                shows.sort_by_key(|(show, _)| show.to_lowercase());
                entries.extend(
                    shows.into_iter().map(|(show, item)| (show, item.path.clone(), item.duration, true)),
                );
            } else {
                let mut movies: Vec<(String, &Item)> =
                    shown.iter().map(|item| (library::movie_title(&item.path), item)).collect();
                movies.sort_by_key(|(title, _)| title.to_lowercase());
                entries.extend(
                    movies.into_iter().map(|(title, item)| (title, item.path.clone(), item.duration, false)),
                );
            }

            let obj = self.obj();
            let mut queue = Vec::new();
            for (title, video, duration, show) in entries {
                let sizer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                sizer.set_size_request(POSTER_WIDTH, POSTER_WIDTH * 3 / 2);
                sizer.add_css_class("gallery-sizer");
                let picture = gtk::Picture::new();
                picture.set_content_fit(gtk::ContentFit::Cover);
                let frame = gtk::Overlay::new();
                frame.set_child(Some(&sizer));
                frame.add_overlay(&picture);
                frame.set_overflow(gtk::Overflow::Hidden);
                frame.add_css_class("poster");
                // Exactly two by three, however wide the grid's cells are
                frame.set_halign(gtk::Align::Center);
                frame.set_hexpand(false);
                let label = gtk::Label::new(Some(&title));
                label.set_wrap(true);
                label.set_lines(2);
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                label.set_justify(gtk::Justification::Center);
                label.set_max_width_chars(14);
                label.add_css_class("poster-title");
                let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
                card.append(&frame);
                card.append(&label);
                card.add_css_class("gallery-card");
                card.set_halign(gtk::Align::Center);
                card.set_focusable(true);
                card.set_accessible_role(gtk::AccessibleRole::Button);
                card.update_property(&[gtk::accessible::Property::Label(&title)]);
                let path = video.clone();
                let name = title.clone();
                on_click(&card, glib::clone!(
                    #[weak]
                    obj,
                    move || {
                        let imp = obj.imp();
                        // Films and shows get the whole window
                        imp.hide_sidebar_for_media();
                        if show {
                            imp.show_source_from(Source::Show(name.clone()), Source::Shows);
                        } else {
                            imp.open_video(&path, std::slice::from_ref(&path));
                        }
                    }
                ));
                self.posters.append(&card);
                queue.push((picture.downgrade(), video, title.clone(), duration, show));
            }
            // One poster after another, so a big library stays quick
            glib::spawn_future_local(async move {
                for (picture, video, title, duration, show) in queue {
                    if picture.upgrade().is_none() {
                        return;
                    }
                    let texture = poster(video, title, duration, show).await;
                    if let (Some(picture), Some(texture)) = (picture.upgrade(), texture) {
                        picture.set_paintable(Some(&texture));
                        fade_in(&picture, 200);
                    }
                }
            });
        }

        /// Asks the photo servers for the search's words, after a pause in
        /// typing; their photos join the ones found here
        fn ask_servers(&self) {
            let query = self.search.text().to_lowercase();
            let generation = self.search_generation.get() + 1;
            self.search_generation.set(generation);
            let asks = query.trim().chars().count() >= 2
                && crate::cloud::accounts().iter().any(|account| crate::cloud::knows_people(account.service));
            self.cloud_searching.set(asks);
            if !asks {
                return;
            }
            let obj = self.obj();
            glib::timeout_add_local_once(
                std::time::Duration::from_millis(450),
                glib::clone!(
                    #[weak]
                    obj,
                    move || {
                        glib::spawn_future_local(async move {
                            if obj.imp().search_generation.get() != generation {
                                return;
                            }
                            let found = crate::cloud::search(&query).await;
                            let imp = obj.imp();
                            if imp.search_generation.get() != generation {
                                return;
                            }
                            imp.cloud_hits.replace((query, found));
                            imp.cloud_searching.set(false);
                            imp.refresh();
                        });
                    }
                ),
            );
        }

        fn person_name(&self, key: &str) -> String {
            self.people
                .borrow()
                .iter()
                .find(|person| person.key() == key)
                .map_or_else(|| gettext("People"), |person| person.name.clone())
        }

        /// A face and name for each person the servers know; asked once a run
        fn fill_people(&self) {
            self.people_grid.remove_all();
            let obj = self.obj();
            if !self.people_known.get() {
                let generation = self.accounts_generation.get();
                // Asked already, for these accounts
                if self.people_asked.replace(Some(generation)) == Some(generation) {
                    return;
                }
                glib::spawn_future_local(glib::clone!(
                    #[weak]
                    obj,
                    async move {
                        let people = crate::cloud::people().await;
                        let imp = obj.imp();
                        // Accounts came or went meanwhile: another ask is under way
                        if imp.accounts_generation.get() != generation {
                            return;
                        }
                        imp.people_asked.set(None);
                        imp.people.replace(people);
                        imp.people_known.set(true);
                        if imp.source.borrow().as_ref() == Some(&Source::People) {
                            imp.refresh();
                        }
                    }
                ));
                return;
            }
            let query = self.search.text().trim().to_lowercase();
            let people: Vec<crate::cloud::Person> =
                self.people.borrow().iter().filter(|person| person.name.to_lowercase().contains(&query)).cloned().collect();
            for person in people {
                let avatar = adw::Avatar::new(96, Some(&person.name), true);
                let name = gtk::Label::new(Some(&person.name));
                name.set_ellipsize(gtk::pango::EllipsizeMode::End);
                name.set_max_width_chars(12);
                name.add_css_class("poster-title");
                let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
                card.append(&avatar);
                card.append(&name);
                card.add_css_class("gallery-card");
                card.set_halign(gtk::Align::Center);
                card.set_focusable(true);
                card.set_accessible_role(gtk::AccessibleRole::Button);
                card.update_property(&[gtk::accessible::Property::Label(&person.name)]);
                let weak = avatar.downgrade();
                let face = person.clone();
                glib::spawn_future_local(async move {
                    let Some(bytes) = crate::cloud::face(&face).await else { return };
                    let texture = match gdk::Texture::from_bytes(&bytes) {
                        Ok(texture) => Some(texture),
                        Err(_) => match glycin::Loader::new_bytes(bytes).load().await {
                            Ok(mut image) => image.next_frame().await.ok().map(|frame| frame.texture()),
                            Err(_) => None,
                        },
                    };
                    if let (Some(avatar), Some(texture)) = (weak.upgrade(), texture) {
                        avatar.set_custom_image(Some(&texture));
                    }
                });
                on_click(&card, glib::clone!(
                    #[weak]
                    obj,
                    move || obj.imp().open_person(person.clone())
                ));
                self.people_grid.append(&card);
            }
        }

        /// The photos `person` is in, asked of their server once a run
        fn open_person(&self, person: crate::cloud::Person) {
            let key = person.key();
            // Nothing was found, or the server did not answer: asked again
            let known = self.person_photos.borrow().get(&key).is_some_and(|photos| !photos.is_empty());
            if !known {
                self.person_photos.borrow_mut().remove(&key);
            }
            self.show_source_from(Source::Person(key.clone()), Source::People);
            if known {
                return;
            }
            let generation = self.accounts_generation.get();
            let obj = self.obj();
            glib::spawn_future_local(glib::clone!(
                #[weak]
                obj,
                async move {
                    let photos = crate::cloud::person_photos(&person).await;
                    let imp = obj.imp();
                    if imp.accounts_generation.get() != generation {
                        return;
                    }
                    imp.person_photos.borrow_mut().insert(key.clone(), photos);
                    if imp.source.borrow().as_ref() == Some(&Source::Person(key)) {
                        imp.refresh();
                    }
                }
            ));
        }

        /// All comics in the library, by series
        fn all_series(&self) -> Vec<crate::comic::Series> {
            let items = self.items.borrow().clone();
            crate::comic::group(
                items.iter().filter(|item| crate::comic::is_comic(&item.path)).map(|item| item.path.clone()),
            )
        }

        /// The series with the id `id`
        fn series(&self, id: &Path) -> Option<crate::comic::Series> {
            self.all_series().into_iter().find(|series| series.id == id)
        }

        /// A book's cover, `width` wide and half again as tall, with the
        /// number of books not yet read in its corner. Loaded once it comes
        /// on screen, as there may be thousands.
        fn comic_cover(&self, cover: &Path, width: i32, unread: usize) -> gtk::Overlay {
            let frame = self.picture_fit(cover, width, width * 3 / 2, gtk::ContentFit::Cover);
            frame.add_css_class("comic-cover");
            frame.set_halign(gtk::Align::Start);
            frame.set_valign(gtk::Align::Start);
            if unread > 0 {
                let badge = gtk::Label::new(Some(&unread.to_string()));
                badge.add_css_class("comic-badge");
                badge.add_css_class("numeric");
                badge.set_halign(gtk::Align::Start);
                badge.set_valign(gtk::Align::Start);
                badge.set_margin_top(6);
                badge.set_margin_start(6);
                badge.set_tooltip_text(Some(&ngettext("{} book not read", "{} books not read", unread as u32)));
                frame.add_overlay(&badge);
            }
            frame
        }

        /// A cover with its name under it
        fn comic_card(&self, cover: &Path, title: &str, unread: usize) -> gtk::Box {
            let frame = self.comic_cover(cover, COMIC_WIDTH, unread);
            let label = gtk::Label::new(Some(title));
            label.set_xalign(0.);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_max_width_chars(1);
            label.set_hexpand(true);
            label.add_css_class("heading");
            let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
            card.set_size_request(COMIC_WIDTH, -1);
            card.append(&frame);
            card.append(&label);
            card.add_css_class("gallery-card");
            card.set_halign(gtk::Align::Center);
            card.set_valign(gtk::Align::Start);
            card.set_margin_top(6);
            card.set_margin_bottom(6);
            card.set_tooltip_text(Some(title));
            card.set_focusable(true);
            card.set_accessible_role(gtk::AccessibleRole::Button);
            card.update_property(&[gtk::accessible::Property::Label(title)]);
            card
        }

        /// Genres as small rounded tags
        fn comic_tags(genres: &[String]) -> gtk::FlowBox {
            let tags = gtk::FlowBox::new();
            tags.set_selection_mode(gtk::SelectionMode::None);
            tags.set_column_spacing(6);
            tags.set_row_spacing(6);
            tags.set_max_children_per_line(12);
            tags.set_halign(gtk::Align::Start);
            for genre in genres {
                let tag = gtk::Label::new(Some(genre));
                tag.add_css_class("comic-tag");
                tags.append(&tag);
            }
            tags.set_visible(!genres.is_empty());
            tags
        }

        /// The summary of a book, wrapped
        fn comic_summary(text: &str) -> gtk::Label {
            let label = gtk::Label::new(Some(text));
            label.set_wrap(true);
            label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            label.set_xalign(0.);
            label.set_valign(gtk::Align::Start);
            label.add_css_class("comic-summary");
            label
        }

        /// A book last read, large: cover, name, genres and summary
        fn comic_hero(&self, book: &Path, series: &crate::comic::Series, progress: crate::comic::Progress) -> gtk::Box {
            let cover = self.comic_cover(book, 200, 0);
            let heading = gtk::Label::new(Some(&series.name));
            heading.add_css_class("title-1");
            heading.set_xalign(0.);
            heading.set_wrap(true);
            let tags = gtk::Box::new(gtk::Orientation::Vertical, 0);
            let summary = Self::comic_summary("");
            summary.set_lines(5);
            summary.set_ellipsize(gtk::pango::EllipsizeMode::End);
            let button = gtk::Button::with_label(&gettext_f(
                "Continue {} · Page {}",
                [crate::comic::title(book), (progress.page + 1).to_string()],
            ));
            button.add_css_class("suggested-action");
            button.add_css_class("pill");
            button.set_halign(gtk::Align::Start);
            button.set_valign(gtk::Align::End);
            button.set_vexpand(true);
            let obj = self.obj();
            let path = book.to_path_buf();
            let series = series.clone();
            button.connect_clicked(glib::clone!(
                #[weak]
                obj,
                move |_| obj.imp().open_comic(&path, &series.name, series.books.clone())
            ));
            let text = gtk::Box::new(gtk::Orientation::Vertical, 10);
            text.set_hexpand(true);
            text.append(&heading);
            text.append(&tags);
            text.append(&summary);
            text.append(&button);
            let hero = gtk::Box::new(gtk::Orientation::Horizontal, 24);
            hero.append(&cover);
            hero.append(&text);
            hero.set_hexpand(true);
            // The summary and genres come from inside the book
            let source = book.to_path_buf();
            let weak_tags = tags.downgrade();
            let weak_summary = summary.downgrade();
            glib::spawn_future_local(async move {
                let Ok(info) = gio::spawn_blocking(move || crate::comic::info(&source)).await else { return };
                if let (Some(tags), Some(summary)) = (weak_tags.upgrade(), weak_summary.upgrade()) {
                    tags.append(&Self::comic_tags(&info.genres));
                    summary.set_label(info.summary.as_deref().unwrap_or_default());
                }
            });
            hero
        }

        /// Comics: the books last read, then a cover for each series and
        /// each book on its own, sorted as chosen
        fn fill_comics(&self) {
            self.comics_library.remove_all();
            while self.comics_hero.n_pages() > 0 {
                self.comics_hero.remove(&self.comics_hero.nth_page(0));
            }
            let progress = crate::comic::progress();
            // With a search, the series with a book that matches
            let shown: HashSet<PathBuf> = self.shown().iter().map(|item| item.path.clone()).collect();
            let mut all = self.all_series();
            all.retain(|series| series.books.iter().any(|book| shown.contains(book)));
            all.sort_by(|a, b| crate::comic::natural_cmp(&a.name, &b.name));
            match settings().string("comics-sort").as_str() {
                "title" => (),
                "added" => {
                    let shown = self.shown();
                    let dates: HashMap<&Path, i64> =
                        shown.iter().map(|item| (item.path.as_path(), item.modified)).collect();
                    all.sort_by_cached_key(|series| {
                        std::cmp::Reverse(series.books.iter().filter_map(|book| dates.get(book.as_path())).max().copied())
                    });
                }
                _ => all.sort_by_cached_key(|series| {
                    std::cmp::Reverse(series.books.iter().filter_map(|book| progress.get(book)).map(|p| p.read_at).max())
                }),
            }
            let obj = self.obj();

            // Books begun and not finished, the last read first
            let mut begun: Vec<(&Path, crate::comic::Progress, &crate::comic::Series)> = all
                .iter()
                .flat_map(|series| series.books.iter().map(move |book| (book.as_path(), series)))
                .filter_map(|(book, series)| Some((book, *progress.get(book)?, series)))
                .filter(|(_, p, _)| p.begun())
                .collect();
            begun.sort_by_key(|(_, p, _)| std::cmp::Reverse(p.read_at));
            begun.truncate(4);
            self.comics_hero_box.set_visible(!begun.is_empty() && self.search.text().is_empty());
            for (book, p, series) in begun {
                self.comics_hero.append(&self.comic_hero(book, series, p));
            }

            for series in all {
                let first = series.books[0].clone();
                let several = series.books.len() > 1;
                let unread = series.books.iter().filter(|book| !progress.get(*book).is_some_and(|p| p.finished())).count();
                let card = self.comic_card(&first, &series.name, if several { unread } else { 0 });
                on_click(&card, glib::clone!(
                    #[weak]
                    obj,
                    move || {
                        let imp = obj.imp();
                        if several {
                            imp.show_source_from(Source::ComicSeries(series.id.clone()), Source::Comics);
                        } else {
                            imp.open_comic(&first, &series.name, series.books.clone());
                        }
                    }
                ));
                self.comics_library.append(&card);
            }
            self.wake_scroll_waiters();
        }

        /// A series: its cover with the read buttons under it; beside it the
        /// name, writer, summary, genres and the books
        fn fill_comic_series(&self) {
            while let Some(child) = self.comic_header.first_child() {
                self.comic_header.remove(&child);
            }
            self.comic_books.remove_all();
            if let Some(parent) = self.comic_books.parent().and_downcast::<gtk::Box>() {
                parent.remove(&self.comic_books);
            }
            let Some(Source::ComicSeries(id)) = self.source.borrow().clone() else {
                return;
            };
            let Some(crate::comic::Series { name, books, .. }) = self.series(&id) else {
                return;
            };
            let progress = crate::comic::progress();
            let obj = self.obj();

            // The first book not read to the end
            let next = books.iter().position(|book| !progress.get(book).is_some_and(|p| p.finished()));
            let cover = self.comic_cover(&books[0], 220, 0);

            let target = books[next.unwrap_or(0)].clone();
            let label = if next.is_none() {
                gettext("Read Again")
            } else if progress.get(&target).is_some_and(|p| p.begun()) {
                gettext("Continue")
            } else if next == Some(0) {
                gettext("Start")
            } else {
                gettext("Read Next")
            };
            let read_button = gtk::Button::with_label(&label);
            read_button.add_css_class("suggested-action");
            read_button.set_hexpand(true);
            let list = books.clone();
            read_button.connect_clicked(glib::clone!(
                #[weak]
                obj,
                #[strong]
                name,
                move |_| {
                    // Read again: every book from its first page
                    if next.is_none() {
                        crate::comic::mark(&list, false);
                    }
                    obj.imp().open_comic(&target, &name, list.clone());
                }
            ));
            // Marks every book read, or none
            let menu = gio::Menu::new();
            menu.append(Some(&gettext("Mark All as _Read")), Some("gallery.comics-mark::read"));
            menu.append(Some(&gettext("Mark All as _Unread")), Some("gallery.comics-mark::unread"));
            let more = gtk::MenuButton::new();
            more.set_icon_name("glance-more-symbolic");
            more.set_menu_model(Some(&menu));
            more.set_tooltip_text(Some(&gettext("More")));
            let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            buttons.append(&read_button);
            buttons.append(&more);
            let left = gtk::Box::new(gtk::Orientation::Vertical, 12);
            left.set_hexpand(false);
            left.append(&cover);
            left.append(&buttons);

            let heading = gtk::Label::new(Some(&name));
            heading.add_css_class("title-2");
            heading.set_xalign(0.);
            heading.set_wrap(true);
            heading.set_selectable(true);
            let writer = gtk::Label::new(None);
            writer.add_css_class("dimmed");
            writer.set_xalign(0.);
            writer.set_wrap(true);
            writer.set_visible(false);
            let summary = Self::comic_summary("");
            summary.set_selectable(true);
            summary.set_visible(false);
            let tags = gtk::Box::new(gtk::Orientation::Vertical, 0);
            let books_title = gtk::Label::new(Some(&ngettext("{} Book", "{} Books", books.len() as u32)));
            books_title.add_css_class("heading");
            books_title.set_xalign(0.);
            books_title.set_margin_top(12);
            let right = gtk::Box::new(gtk::Orientation::Vertical, 6);
            right.set_hexpand(true);
            right.append(&heading);
            right.append(&writer);
            right.append(&summary);
            right.append(&tags);
            right.append(&books_title);
            right.append(&self.comic_books);
            self.comic_header.append(&left);
            self.comic_header.append(&right);

            // Writer, summary and genres from inside the first book
            let source = books[0].clone();
            glib::spawn_future_local(glib::clone!(
                #[weak]
                writer,
                #[weak]
                summary,
                #[weak]
                tags,
                async move {
                    let Ok(info) = gio::spawn_blocking(move || crate::comic::info(&source)).await else { return };
                    if let Some(name) = info.writer {
                        writer.set_label(&name);
                        writer.set_visible(true);
                    }
                    if let Some(text) = info.summary {
                        summary.set_label(&text);
                        summary.set_visible(true);
                    }
                    tags.append(&Self::comic_tags(&info.genres));
                }
            ));

            // With a search, only the books that match
            let shown: HashSet<PathBuf> = self.shown().iter().map(|item| item.path.clone()).collect();
            for book in books.iter().filter(|book| shown.contains(*book)) {
                let p = progress.get(book);
                let row = adw::ActionRow::new();
                row.set_title(&glib::markup_escape_text(&crate::comic::title(book)));
                row.set_activatable(true);
                if let Some(p) = p.filter(|p| p.begun()) {
                    let state = gtk::Label::new(Some(&gettext_f(
                        "Page {} of {}",
                        [(p.page + 1).to_string(), p.pages.to_string()],
                    )));
                    state.add_css_class("dimmed");
                    state.add_css_class("numeric");
                    row.add_suffix(&state);
                }
                // Read books fade, as in a list of chapters
                if p.is_some_and(|p| p.finished()) {
                    row.add_css_class("comic-read-row");
                }
                let path = book.clone();
                let list = books.clone();
                row.connect_activated(glib::clone!(
                    #[weak]
                    obj,
                    #[strong]
                    name,
                    move |_| obj.imp().open_comic(&path, &name, list.clone())
                ));
                self.comic_books.append(&row);
            }
            self.wake_scroll_waiters();
        }

        /// Reads `path` in the whole window, going on through the `books` of
        /// the series `name`
        fn open_comic(&self, path: &Path, name: &str, books: Vec<PathBuf>) {
            self.hide_sidebar_for_media();
            self.reader.open(path, name, books);
            self.pages.set_visible_child_name("reader");
            // Only once it shows, or the keys go on to the grid
            self.reader.grab_focus();
        }

        /// A show's seasons in the drop-down, keeping the season chosen
        pub(super) fn fill_show(&self) {
            let mut seasons: Vec<u32> = self
                .shown()
                .iter()
                .filter_map(|item| library::episode(&item.path).map(|episode| episode.season))
                .collect();
            seasons.sort_unstable();
            seasons.dedup();
            let chosen = self.season_list.borrow().get(self.seasons.selected() as usize).copied();
            let labels: Vec<String> = seasons
                .iter()
                .map(|season| gettext_f("Season {}", [season.to_string()]))
                .collect();
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            self.season_list.replace(seasons.clone());
            self.seasons.set_model(Some(&gtk::StringList::new(&labels)));
            self.seasons.set_visible(seasons.len() > 1);
            let index = chosen.and_then(|season| seasons.iter().position(|x| *x == season)).unwrap_or(0);
            self.seasons.set_selected(index as u32);
            self.fill_show_header();
            self.fill_episodes();
        }

        /// The show's poster and name, how many episodes there are, and a
        /// button to go on where it was left
        fn fill_show_header(&self) {
            while let Some(child) = self.show_header.first_child() {
                self.show_header.remove(&child);
            }
            let Some(Source::Show(name)) = self.source.borrow().clone() else {
                return;
            };
            let mut episodes: Vec<(library::Episode, Item)> = self
                .shown()
                .iter()
                .filter_map(|item| Some((library::episode(&item.path)?, item.clone())))
                .collect();
            episodes.sort_by(|a, b| a.0.cmp(&b.0));
            let Some((_, first)) = episodes.first().cloned() else {
                return;
            };
            let files: Vec<gio::File> = episodes.iter().map(|(_, item)| gio::File::for_path(&item.path)).collect();
            let states = crate::widgets::video_player::watch_states(&files);
            // The first episode not played to the end, where it was left
            let next = states.iter().position(|(_, watched)| !watched).unwrap_or(0);
            let (next_episode, next_item) = episodes[next].clone();
            let resume_at = states[next].0;

            let sizer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            sizer.set_size_request(120, 180);
            sizer.add_css_class("gallery-sizer");
            let picture = gtk::Picture::new();
            picture.set_content_fit(gtk::ContentFit::Cover);
            let frame = gtk::Overlay::new();
            frame.set_child(Some(&sizer));
            frame.add_overlay(&picture);
            frame.set_overflow(gtk::Overflow::Hidden);
            frame.add_css_class("poster");
            frame.set_valign(gtk::Align::Start);
            let weak = picture.downgrade();
            let title = name.clone();
            glib::spawn_future_local(async move {
                if let Some(texture) = poster(first.path.clone(), title, first.duration, true).await
                    && let Some(picture) = weak.upgrade()
                {
                    picture.set_paintable(Some(&texture));
                    fade_in(&picture, 200);
                }
            });

            let heading = gtk::Label::new(Some(&name));
            heading.add_css_class("title-1");
            heading.set_halign(gtk::Align::Start);
            heading.set_wrap(true);
            heading.set_xalign(0.);
            let seasons = self.season_list.borrow().len() as u32;
            let count = ngettext("{} episode", "{} episodes", episodes.len() as u32)
                .replace("{}", &episodes.len().to_string());
            let detail = if seasons > 1 {
                // Translators: Seasons and episodes, such as "3 seasons · 24 episodes"
                gettext_f(
                    "{} · {}",
                    [ngettext("{} season", "{} seasons", seasons).replace("{}", &seasons.to_string()), count],
                )
            } else {
                count
            };
            let detail = gtk::Label::new(Some(&detail));
            detail.add_css_class("dimmed");
            detail.set_halign(gtk::Align::Start);

            let episode_name = gettext_f(
                "S{} E{}",
                [next_episode.season.to_string(), next_episode.number.to_string()],
            );
            let play_label = match resume_at {
                Some(seconds) => gettext_f(
                    "Resume {} · {}",
                    [episode_name, crate::widgets::video_player::format_time(gst::ClockTime::from_seconds(seconds as u64))],
                ),
                None => gettext_f("Play {}", [episode_name]),
            };
            let play = gtk::Button::with_label(&play_label);
            play.add_css_class("pill");
            play.add_css_class("suggested-action");
            let list: Vec<PathBuf> = episodes.iter().map(|(_, item)| item.path.clone()).collect();
            let path = next_item.path.clone();
            play.connect_clicked(glib::clone!(
                #[weak(rename_to = gallery)]
                self.obj(),
                #[strong]
                list,
                move |_| gallery.imp().open_video(&path, &list)
            ));
            let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            buttons.set_margin_top(12);
            buttons.append(&play);
            if resume_at.is_some() {
                let restart = gtk::Button::with_label(&gettext("From the Start"));
                restart.add_css_class("pill");
                let path = next_item.path.clone();
                restart.connect_clicked(glib::clone!(
                    #[weak(rename_to = gallery)]
                    self.obj(),
                    move |_| {
                        crate::widgets::video_player::forget_saved_position(&gio::File::for_path(&path));
                        gallery.imp().open_video(&path, &list);
                    }
                ));
                buttons.append(&restart);
            }

            let text = gtk::Box::new(gtk::Orientation::Vertical, 4);
            text.set_valign(gtk::Align::End);
            text.append(&heading);
            text.append(&detail);
            text.append(&buttons);
            self.show_header.append(&frame);
            self.show_header.append(&text);
        }

        /// The chosen season's episodes, in order, each with a picture,
        /// its number and name and how long it is
        fn fill_episodes(&self) {
            self.episodes.remove_all();
            let Some(season) = self.season_list.borrow().get(self.seasons.selected() as usize).copied() else {
                return;
            };
            let mut episodes: Vec<(library::Episode, Item)> = self
                .shown()
                .iter()
                .filter_map(|item| Some((library::episode(&item.path)?, item.clone())))
                .filter(|(episode, _)| episode.season == season)
                .collect();
            episodes.sort_by(|a, b| a.0.cmp(&b.0));
            self.season_label.set_label(&gettext_f("Season {}", [season.to_string()]));
            self.episode_paths
                .replace(episodes.iter().map(|(_, item)| item.path.clone()).collect());
            let files: Vec<gio::File> = episodes.iter().map(|(_, item)| gio::File::for_path(&item.path)).collect();
            let states = crate::widgets::video_player::watch_states(&files);
            // Episode names from the internet, looked up once per show
            let show = episodes.first().map(|(episode, _)| episode.show.clone()).unwrap_or_default();
            let names = self.episode_names.borrow().get(&show).cloned();
            if names.is_none() && !show.is_empty() {
                let obj = self.obj();
                glib::spawn_future_local(glib::clone!(
                    #[weak]
                    obj,
                    async move {
                        let found = crate::media_info::show(&show).await.map(|info| info.episodes);
                        let imp = obj.imp();
                        imp.episode_names.borrow_mut().insert(show.clone(), found.unwrap_or_default());
                        if imp.source.borrow().as_ref() == Some(&Source::Show(show)) {
                            imp.fill_episodes();
                        }
                    }
                ));
            }
            for ((episode, item), (left_at, watched)) in episodes.into_iter().zip(states) {
                let picture = self.picture(&item.path, 0);
                // How far it was watched, along the picture's bottom
                let fraction = match (left_at, item.duration) {
                    _ if watched => Some(1.),
                    (Some(at), Some(total)) if total > 0 => Some((at / f64::from(total)).clamp(0., 1.)),
                    _ => None,
                };
                if let Some(fraction) = fraction {
                    let progress = gtk::ProgressBar::new();
                    progress.set_fraction(fraction);
                    progress.add_css_class("episode-progress");
                    progress.set_valign(gtk::Align::End);
                    picture.add_overlay(&progress);
                }
                if let Some(sizer) = picture.child() {
                    sizer.set_size_request(160, 90);
                }
                picture.set_valign(gtk::Align::Center);
                picture.add_css_class("episode-picture");
                let known = names
                    .as_ref()
                    .and_then(|names| names.get(&(episode.season, episode.number)))
                    .cloned()
                    .unwrap_or_default();
                let name = if known.is_empty() { episode.title.clone() } else { known };
                let title = if name.is_empty() {
                    gettext_f("Episode {}", [episode.number.to_string()])
                } else {
                    format!("{}. {}", episode.number, name)
                };
                let title = gtk::Label::new(Some(&title));
                title.add_css_class("heading");
                title.set_halign(gtk::Align::Start);
                title.set_wrap(true);
                title.set_xalign(0.);
                let text = gtk::Box::new(gtk::Orientation::Vertical, 4);
                text.set_valign(gtk::Align::Center);
                text.append(&title);
                if let Some(seconds) = item.duration {
                    let minutes = gettext_f("{} min", [(seconds.div_ceil(60)).to_string()]);
                    let line = match left_at {
                        _ if watched => gettext_f("Watched · {}", [minutes]),
                        Some(at) => gettext_f(
                            "{} min left",
                            [((f64::from(seconds) - at).max(0.) / 60.).ceil().max(1.).to_string()],
                        ),
                        None => minutes,
                    };
                    let length = gtk::Label::new(Some(&line));
                    length.add_css_class("dimmed");
                    length.set_halign(gtk::Align::Start);
                    text.append(&length);
                }
                let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                content.set_margin_top(6);
                content.set_margin_bottom(6);
                content.set_margin_start(6);
                content.set_margin_end(6);
                content.append(&picture);
                text.set_hexpand(true);
                content.append(&text);
                if watched {
                    let check = gtk::Image::from_icon_name("glance-check-circle-symbolic");
                    check.add_css_class("dimmed");
                    check.set_margin_end(6);
                    check.set_tooltip_text(Some(&gettext("Watched")));
                    content.append(&check);
                }
                let row = gtk::ListBoxRow::new();
                row.set_child(Some(&content));
                row.set_activatable(true);
                self.episodes.append(&row);
            }
            self.wake_scroll_waiters();
        }

        fn toast(&self, text: &str) {
            if let Some(window) = self.obj().root().and_downcast::<crate::widgets::LpWindow>() {
                // Plain text, as names may have an "&" in them
                let toast = adw::Toast::builder().title(text).use_markup(false).timeout(3).build();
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

/// The size heading a file of `bytes` goes under
fn size_group(bytes: u64) -> String {
    const MB: u64 = 1024 * 1024;
    match bytes {
        b if b >= 100 * MB => gettext("Over 100 MB"),
        b if b >= 10 * MB => gettext("10 to 100 MB"),
        b if b >= MB => gettext("1 to 10 MB"),
        _ => gettext("Under 1 MB"),
    }
}

/// Thirty days ago, as file modification times count
fn recent_since() -> i64 {
    glib::real_time() / 1_000_000 - 30 * 24 * 60 * 60
}

/// Year, month and day
type Day = (i32, u32, u32);

/// Today's year, month and day, looked up at most once a minute
fn today() -> Option<(i32, u32, u32)> {
    thread_local! {
        static TODAY: Cell<Option<(i64, Day)>> = const { Cell::new(None) };
    }
    let now = glib::monotonic_time() / 1_000_000;
    TODAY.with(|today| {
        if let Some((at, date)) = today.get()
            && now - at < 60
        {
            return Some(date);
        }
        let local = glib::DateTime::now_local().ok()?;
        let date = (local.year(), local.month() as u32, local.day_of_month() as u32);
        today.set(Some((now, date)));
        Some(date)
    })
}

/// Whether `item` was taken on today's date in an earlier year
fn is_memory(item: &Item) -> bool {
    let Some((year, month, day)) = today() else {
        return false;
    };
    chrono::DateTime::from_timestamp(item.date, 0)
        .is_some_and(|date| date.year() < year && date.month() == month && date.day() == day)
}

/// Whether `widget` is on screen in its scrolled view, or within a screen
/// of it, so the next thumbnails come before they are scrolled to
fn near_screen(widget: &impl IsA<gtk::Widget>) -> bool {
    if !widget.is_mapped() {
        return false;
    }
    let Some(scroll) = widget.ancestor(gtk::ScrolledWindow::static_type()) else {
        return true;
    };
    // Not laid out yet: unknown, so not near
    let Some(bounds) = widget.compute_bounds(&scroll).filter(|b| b.width() > 0.) else {
        return false;
    };
    let height = scroll.height() as f32;
    bounds.y() + bounds.height() > -height && bounds.y() < 2. * height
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
    // The folder of a cloud photo is only its id on the server
    let parts = if crate::cloud::is_remote(&item.path) { 1 } else { 2 };
    item.path
        .iter()
        .rev()
        .take(parts)
        .any(|part| part.to_string_lossy().to_lowercase().contains(query))
        || month_title(year, month).to_lowercase().contains(query)
}

/// Groups of copies: files with the same content, and photos whose
/// thumbnails look alike, taken within a day of each other
fn find_duplicates(items: &[Item]) -> Vec<Vec<Item>> {
    let mut groups: Vec<Vec<Item>> = Vec::new();
    let mut grouped: HashSet<PathBuf> = HashSet::new();

    // Same content: same length first, then the same checksum
    let mut by_length: HashMap<u64, Vec<&Item>> = HashMap::new();
    for item in items {
        if let Ok(metadata) = std::fs::metadata(&item.path) {
            by_length.entry(metadata.len()).or_default().push(item);
        }
    }
    for same_length in by_length.values().filter(|list| list.len() > 1) {
        let mut by_sum: HashMap<String, Vec<Item>> = HashMap::new();
        for item in same_length {
            if let Some(sum) = file_checksum(&item.path) {
                by_sum.entry(sum).or_default().push((*item).clone());
            }
        }
        for group in by_sum.into_values().filter(|group| group.len() > 1) {
            grouped.extend(group.iter().map(|item| item.path.clone()));
            groups.push(group);
        }
    }

    // Look alike: a fingerprint of the thumbnail, compared with photos
    // taken around the same time
    let mut prints: Vec<(&Item, u64)> = items
        .iter()
        .filter(|item| !item.video && !grouped.contains(&item.path))
        .filter_map(|item| thumbnail_print(&item.path).map(|print| (item, print)))
        .collect();
    prints.sort_by_key(|(item, _)| item.date);
    let mut used = vec![false; prints.len()];
    for i in 0..prints.len() {
        if used[i] {
            continue;
        }
        let mut group = vec![prints[i].0.clone()];
        for j in i + 1..prints.len() {
            if prints[j].0.date - prints[i].0.date > 24 * 60 * 60 {
                break;
            }
            if !used[j] && (prints[i].1 ^ prints[j].1).count_ones() <= 4 {
                used[j] = true;
                group.push(prints[j].0.clone());
            }
        }
        if group.len() > 1 {
            groups.push(group);
        }
    }
    groups.sort_by_key(|group| std::cmp::Reverse(group[0].date));
    groups
}

/// The copy to keep: the most pixels, then the largest file, then the
/// oldest, which is most likely the original
fn best_copy(group: &[Item]) -> PathBuf {
    group
        .iter()
        .max_by_key(|item| {
            let pixels = item.size.map_or(0, |(w, h)| w as u64 * h as u64);
            let bytes = std::fs::metadata(&item.path).map_or(0, |m| m.len());
            (pixels, bytes, std::cmp::Reverse(item.modified))
        })
        .map(|item| item.path.clone())
        .unwrap_or_default()
}

/// Checksum of the file at `path`, read a piece at a time
fn file_checksum(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let mut checksum = glib::Checksum::new(glib::ChecksumType::Md5)?;
    let mut buffer = vec![0; 1 << 20];
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        checksum.update(&buffer[..read]);
    }
    checksum.string().map(|x| x.to_string())
}

/// Difference hash of the cached thumbnail of `path`: 64 bits, one per
/// pair of neighbouring cells of a 9 × 8 grey grid
fn thumbnail_print(path: &Path) -> Option<u64> {
    let uri = gio::File::for_path(path).uri().to_string();
    let cache = glib::user_cache_dir();
    let candidates = [
        cache_file(&cache.join("thumbnails").join("large"), &uri),
        cache_file(&cache.join("thumbnails").join("normal"), &uri),
        own_thumbnail(&uri, false),
        own_thumbnail(&uri, true),
    ];
    let texture = candidates
        .iter()
        .find_map(|candidate| gdk::Texture::from_filename(candidate).ok())?;
    let (width, height) = (texture.width() as usize, texture.height() as usize);
    if width < 9 || height < 8 {
        return None;
    }
    let stride = width * 4;
    let mut pixels = vec![0; stride * height];
    texture.download(&mut pixels, stride);
    let grey = |x: usize, y: usize| -> u32 {
        let px = x * width / 9;
        let py = y * height / 8;
        let i = py * stride + px * 4;
        pixels[i] as u32 * 3 + pixels[i + 1] as u32 * 6 + pixels[i + 2] as u32
    };
    let mut print = 0_u64;
    for y in 0..8 {
        for x in 0..8 {
            print = (print << 1) | u64::from(grey(x, y) > grey(x + 1, y));
        }
    }
    Some(print)
}

/// Copies of `paths` in `folder`, scaled so their longest side is at most
/// `longest` pixels; returns how many were saved
async fn export(paths: &[PathBuf], folder: &Path, longest: Option<f64>) -> u32 {
    let mut done = 0;
    for path in paths {
        let file = gio::File::for_path(path);
        let target = free_target(path, folder);
        let Some(longest) = longest else {
            if std::fs::copy(path, &target).is_ok() {
                done += 1;
            }
            continue;
        };
        let Ok(image) = glycin::Loader::new(file.clone()).load().await else {
            continue;
        };
        let details = image.details();
        let side = details.width().max(details.height()) as f64;
        let edits = crate::editing::render::PixelEdits {
            resize: (side > longest).then(|| longest / side),
            ..Default::default()
        };
        if edits.resize.is_none() {
            if std::fs::copy(path, &target).is_ok() {
                done += 1;
            }
            continue;
        }
        if let Ok(bytes) =
            crate::editing::render::render(file, None, edits, None, &gio::Cancellable::new()).await
            && std::fs::write(&target, bytes).is_ok()
        {
            done += 1;
        }
    }
    done
}

fn hash_code(salt: &str, code: &str) -> String {
    glib::compute_checksum_for_string(glib::ChecksumType::Sha256, format!("{salt}{code}"))
        .map(|x| x.to_string())
        .unwrap_or_default()
}

fn check_code(stored: &str, code: &str) -> bool {
    stored
        .split_once(':')
        .is_some_and(|(salt, hash)| hash_code(salt, code) == hash)
}

/// A free name for `path` in the folder `dir`
fn free_target(path: &Path, dir: &Path) -> PathBuf {
    let mut target = dir.join(path.file_name().unwrap_or_default());
    let mut n = 2;
    while target.exists() {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let extension = path
            .extension()
            .map(|x| format!(".{}", x.to_string_lossy()))
            .unwrap_or_default();
        target = dir.join(format!("{stem} ({n}){extension}"));
        n += 1;
    }
    target
}

fn copy_into(path: &Path, album: &Path) -> std::io::Result<()> {
    std::fs::copy(path, free_target(path, album)).map(|_| ())
}

/// Moves `path` into the folder `album`, keeping its name unless taken, and
/// returns where it went; a file already in the album stays
fn move_into(path: &Path, album: &Path) -> std::io::Result<PathBuf> {
    if path.parent() == Some(album) {
        return Ok(path.to_path_buf());
    }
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
    Ok(target)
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

/// Plays `path` muted over its tile after a short rest of the pointer
fn start_preview(tile: &gtk::Overlay, path: &Path) {
    stop_preview(tile);
    // Nothing to play until it is downloaded
    if crate::cloud::is_missing(path) {
        return;
    }
    let path = path.to_path_buf();
    let source = glib::timeout_add_local_once(
        std::time::Duration::from_millis(600),
        glib::clone!(
            #[weak]
            tile,
            move || {
                // Done, so leaving the tile must not remove it again
                let _ = unsafe { tile.steal_data::<glib::SourceId>("preview-timeout") };
                let media = gtk::MediaFile::for_filename(&path);
                media.set_muted(true);
                media.set_loop(true);
                media.play();
                let preview = gtk::Picture::for_paintable(&media);
                preview.set_content_fit(gtk::ContentFit::Cover);
                preview.set_can_target(false);
                preview.add_css_class("gallery-preview");
                tile.add_overlay(&preview);
                unsafe { tile.set_data("preview", preview) };
            }
        ),
    );
    unsafe { tile.set_data("preview-timeout", source) };
}

fn stop_preview(tile: &gtk::Overlay) {
    unsafe {
        if let Some(source) = tile.steal_data::<glib::SourceId>("preview-timeout") {
            source.remove();
        }
        if let Some(preview) = tile.steal_data::<gtk::Picture>("preview") {
            if let Some(media) = preview.paintable().and_downcast::<gtk::MediaStream>() {
                media.pause();
            }
            tile.remove_overlay(&preview);
        }
    }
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
        // A picture of the grid, which shows behind the photo while a swipe
        // down shrinks it away
        if imp.pages.visible_child_name().as_deref() != Some("viewer")
            && let Some(grid) = imp.pages.child_by_name("grid")
            && grid.is_mapped()
        {
            let picture = gtk::WidgetPaintable::new(Some(&grid)).current_image();
            imp.viewer.set_backdrop(Some(picture));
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

    /// Back from a photo to the grid; back from a film, the sidebar too
    pub fn show_grid(&self) {
        let imp = self.imp();
        imp.pages.set_visible_child_name("grid");
        // Back from an episode: its progress shows, once the player paused
        // and kept where it was left
        if matches!(imp.source.borrow().as_ref(), Some(Source::Show(_))) {
            let gallery = self.downgrade();
            glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                if let Some(gallery) = gallery.upgrade()
                    && matches!(gallery.imp().source.borrow().as_ref(), Some(Source::Show(_)))
                {
                    gallery.imp().fill_show();
                }
            });
        }
        if !matches!(imp.source.borrow().as_ref(), Some(Source::Show(_)))
            && let Some(shown) = imp.sidebar_before_media.take()
        {
            imp.split.set_show_sidebar(shown);
        }
    }

    pub fn shows_viewer(&self) -> bool {
        self.imp().pages.visible_child_name().as_deref() == Some("viewer")
    }

    /// Full screen shows only the photo or video; the sidebar comes back after
    pub fn set_fullscreen(&self, fullscreen: bool) {
        let imp = self.imp();
        if fullscreen {
            imp.sidebar_before_fullscreen.set(Some(imp.split.shows_sidebar()));
            imp.split.set_show_sidebar(false);
        } else if let Some(shown) = imp.sidebar_before_fullscreen.take() {
            imp.split.set_show_sidebar(shown);
        }
    }

    /// Shows or hides the sidebar
    pub fn toggle_sidebar(&self) {
        let split = &self.imp().split;
        split.set_show_sidebar(!split.shows_sidebar());
    }

    /// Calls `open` with the path of a clicked photo or video
    pub fn connect_open(&self, open: impl Fn(&Path, &[PathBuf], bool) + 'static) {
        self.imp().open.replace(Some(Box::new(open)));
    }

    /// When and where the photo at `path` was taken: "12 June 2025", and
    /// its town when known
    pub fn describe(&self, path: &Path) -> Option<(String, Option<String>)> {
        let imp = self.imp();
        let items = imp.items.borrow();
        let item = items.iter().find(|item| item.path == path)?;
        let date = chrono::DateTime::from_timestamp(item.date, 0)?;
        // Translators: Day, month and year, such as "12 June 2025"
        let text = gettext_f(
            "{} {} {}",
            [date.day().to_string(), month_name(date.month()), date.year().to_string()],
        );
        let place = imp
            .place_names
            .borrow()
            .get(path)
            .cloned()
            .or_else(|| item.location.and_then(library::place_name));
        Some((text, place))
    }

    /// Whether `path` is a film or an episode of a show
    pub fn is_film_or_episode(&self, path: &Path) -> bool {
        library::episode(path).is_some()
            || self
                .imp()
                .items
                .borrow()
                .iter()
                .any(|item| item.path == path && library::is_movie(item))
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

    /// Takes `path` out of the gallery at once, after it was deleted
    pub fn forget(&self, path: &Path) {
        let imp = self.imp();
        let items: Vec<Item> = imp.items.borrow().iter().filter(|item| item.path != path).cloned().collect();
        imp.items.replace(Rc::new(items));
        imp.refresh();
    }

    /// Scans again after files were moved or deleted
    pub fn rescan(&self) {
        let imp = self.imp();
        imp.device_items.borrow_mut().clear();
        // A device page reads the device again
        if let Some(source @ Source::Device(_)) = imp.source.borrow().clone() {
            imp.show_source(source);
        }
        self.load();
    }

    /// Shows the cached library at once, then scans for changes
    pub fn load(&self) {
        let imp = self.imp();
        library::SKIP_SMALL.store(
            settings().boolean("skip-small-images"),
            std::sync::atomic::Ordering::Relaxed,
        );
        // Asked again while scanning: once more when this scan is done
        if imp.scanning.replace(true) {
            imp.rescan_pending.set(true);
            return;
        }
        // Shown again: refreshed only if something changed
        let mut known = imp.items.borrow().as_ref().clone();
        if known.is_empty() {
            imp.stack.set_visible_child_name("loading");
            let start = std::time::Instant::now();
            known = library::cached();
            let read = start.elapsed();
            if !known.is_empty() {
                imp.items.replace(Rc::new(known.clone()));
                imp.fill_sidebar();
                imp.refresh();
            }
            tracing::debug!(
                "Cached library: {} items read in {read:?}, shown in {:?}",
                known.len(),
                start.elapsed()
            );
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
                if imp.rescan_pending.replace(false) {
                    obj.load();
                }
                if *imp.items.borrow().as_ref() != scanned {
                    imp.items.replace(Rc::new(scanned));
                    imp.fill_sidebar();
                    imp.refresh();
                } else if imp.items.borrow().is_empty() {
                    imp.refresh();
                }
                obj.warm_thumbnails();
                obj.back_up();
                // Photos added or removed in the cloud since
                if crate::cloud::sync(false).await {
                    obj.load();
                }
            }
        ));
    }

    /// Sends the photos and videos here the backup account lacks to it
    fn back_up(&self) {
        if crate::cloud::backup_account().is_none() {
            return;
        }
        let imp = self.imp();
        let hidden = imp.hidden.borrow();
        let paths: Vec<(PathBuf, Option<PathBuf>)> = imp
            .items
            .borrow()
            .iter()
            .filter(|item| {
                !crate::cloud::is_remote(&item.path)
                    && !crate::comic::is_comic(&item.path)
                    && !hidden.contains(&item.path)
            })
            .map(|item| (item.path.clone(), Some(thumbnail_file(&item.path))))
            .collect();
        glib::spawn_future_local(crate::cloud::back_up(paths));
    }

    /// Makes the thumbnails the library lacks while the app is idle, one at
    /// a time and only while no thumbnail is wanted on screen, so later
    /// scrolling finds them ready
    fn warm_thumbnails(&self) {
        let imp = self.imp();
        let generation = imp.warm_generation.get().wrapping_add(1);
        imp.warm_generation.set(generation);
        let paths: Vec<(PathBuf, bool)> =
            imp.items.borrow().iter().map(|item| (item.path.clone(), item.video)).collect();
        let obj = self.downgrade();
        glib::spawn_future_local(async move {
            let current = || obj.upgrade().is_some_and(|obj| obj.imp().warm_generation.get() == generation);
            glib::timeout_future_seconds(5).await;
            for chunk in paths.chunks(256) {
                let chunk = chunk.to_vec();
                let missing = gio::spawn_blocking(move || {
                    chunk
                        .into_iter()
                        .filter(|(path, video)| !has_saved_thumbnail(path, *video))
                        .map(|(path, _)| path)
                        .collect::<Vec<_>>()
                })
                .await
                .unwrap_or_default();
                for path in missing {
                    // Waits while thumbnails for the screen are loading
                    loop {
                        if !current() {
                            return;
                        }
                        let thumbnails = Thumbnails::shared();
                        if thumbnails.running.get() == 0 && thumbnails.waiting.borrow().is_empty() {
                            break;
                        }
                        glib::timeout_future(std::time::Duration::from_millis(500)).await;
                    }
                    let _ = load(path).await;
                    // A pause, so the app stays quick to respond
                    glib::timeout_future(std::time::Duration::from_millis(30)).await;
                }
                if !current() {
                    return;
                }
            }
        });
    }
}

/// Whether a thumbnail of `path` newer than the file is saved, in Blick's
/// cache or for photos in the system's
fn has_saved_thumbnail(path: &Path, video: bool) -> bool {
    let uri = gio::File::for_path(path).uri().to_string();
    let Some(modified) = std::fs::metadata(path).and_then(|m| m.modified()).ok() else {
        return true;
    };
    let mut candidates = vec![own_thumbnail(&uri, false), own_thumbnail(&uri, true)];
    if !video {
        let cache = glib::user_cache_dir().join("thumbnails");
        candidates.push(cache_file(&cache.join("large"), &uri));
        candidates.push(cache_file(&cache.join("normal"), &uri));
    }
    candidates.iter().any(|candidate| {
        std::fs::metadata(candidate).and_then(|m| m.modified()).is_ok_and(|saved| saved >= modified)
    })
}

/// Thumbnails from the system's thumbnail cache, else made and kept in
/// Blick's own cache
#[derive(Debug, Default)]
pub struct Thumbnails {
    /// Most recently used last
    memory: RefCell<indexmap::IndexMap<PathBuf, gdk::Texture>>,
    /// Larger thumbnails for big tiles, most recently used last
    sharp: RefCell<indexmap::IndexMap<PathBuf, gdk::Texture>>,
    sharp_bytes: Cell<usize>,
    sharp_pending: RefCell<HashSet<PathBuf>>,
    /// Thumbnails being loaded, with whoever waits for them as well
    pending: RefCell<HashMap<PathBuf, Vec<async_channel::Sender<Option<gdk::Texture>>>>>,
    running: Cell<usize>,
    waiting: RefCell<Vec<async_channel::Sender<()>>>,
    /// Bytes of pixels the thumbnails in memory hold
    memory_bytes: Cell<usize>,
}

/// Bytes of thumbnails kept in memory: about 250 photos
const MEMORY_LIMIT: usize = 48 * 1024 * 1024;
/// Longest side of a thumbnail
const THUMB_SIZE: i32 = 512;
/// Longest side of the larger thumbnails big tiles show, loaded only for them
const SHARP_SIZE: i32 = 1024;
/// Bytes of larger thumbnails kept in memory
const SHARP_LIMIT: usize = 64 * 1024 * 1024;
/// Longest side of a video's thumbnail: videos are wide, and a square tile
/// shows only the middle of the frame, so it needs more pixels to be sharp
const VIDEO_THUMB_SIZE: i32 = 512;

/// Bytes of pixels `texture` holds in memory
fn texture_bytes(texture: &gdk::Texture) -> usize {
    texture.width() as usize * texture.height() as usize * 4
}

impl Thumbnails {
    /// The one loader the gallery and the folder strip share, so they load
    /// a few at a time together and keep one set in memory
    pub fn shared() -> Rc<Self> {
        thread_local! {
            static SHARED: Rc<Thumbnails> = Rc::default();
        }
        SHARED.with(Rc::clone)
    }

    /// The thumbnail of `path` if it is in memory, else Blick's saved one;
    /// a small file, read at once
    pub fn cached(&self, path: &Path) -> Option<gdk::Texture> {
        if let Some(texture) = self.memory.borrow().get(path) {
            return Some(texture.clone());
        }
        let uri = gio::File::for_path(path).uri().to_string();
        let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        [own_thumbnail(&uri, false), own_thumbnail(&uri, true)]
            .into_iter()
            .find_map(|candidate| {
                let saved = std::fs::metadata(&candidate).and_then(|m| m.modified()).ok()?;
                if modified.is_some_and(|modified| saved < modified) {
                    return None;
                }
                gdk::Texture::from_filename(&candidate).ok()
            })
    }

    /// Drops the thumbnail of `path`, after it changed
    fn forget(&self, path: &Path) {
        if let Some(texture) = self.memory.borrow_mut().shift_remove(path) {
            self.memory_bytes.set(self.memory_bytes.get().saturating_sub(texture_bytes(&texture)));
        }
        if let Some(texture) = self.sharp.borrow_mut().shift_remove(path) {
            self.sharp_bytes.set(self.sharp_bytes.get().saturating_sub(texture_bytes(&texture)));
        }
    }

    /// The larger thumbnail of `path`, for a big tile; none while another
    /// tile is already loading it
    async fn sharp(&self, path: &Path) -> Option<gdk::Texture> {
        {
            let mut sharp = self.sharp.borrow_mut();
            if let Some(index) = sharp.get_index_of(path) {
                let last = sharp.len() - 1;
                sharp.move_index(index, last);
                return sharp.get_index(last).map(|(_, texture)| texture.clone());
            }
        }
        if !self.sharp_pending.borrow_mut().insert(path.to_path_buf()) {
            return None;
        }
        let texture = load_sized(path.to_path_buf(), SHARP_SIZE).await;
        self.sharp_pending.borrow_mut().remove(path);
        // Making one may read the whole photo, tens of megabytes the
        // allocator would otherwise keep
        // SAFETY: malloc_trim only returns free memory to the system
        unsafe {
            libc::malloc_trim(0);
        }
        let texture = texture?;
        let mut sharp = self.sharp.borrow_mut();
        let mut bytes = self.sharp_bytes.get() + texture_bytes(&texture);
        while bytes > SHARP_LIMIT
            && let Some((_, old)) = sharp.shift_remove_index(0)
        {
            bytes = bytes.saturating_sub(texture_bytes(&old));
        }
        if let Some(old) = sharp.insert(path.to_path_buf(), texture.clone()) {
            bytes = bytes.saturating_sub(texture_bytes(&old));
        }
        self.sharp_bytes.set(bytes);
        Some(texture)
    }

    /// The thumbnail of `path`, waited for in turn
    async fn get(&self, path: &Path, alive: impl Fn() -> bool) -> Option<gdk::Texture> {
        match self.fetch(path, alive).await {
            Fetch::Done(texture) => texture,
            Fetch::Skipped => None,
        }
    }

    /// The thumbnail of `path`; skipped when `alive` says it is no longer
    /// needed by the time it is its turn
    async fn fetch(&self, path: &Path, alive: impl Fn() -> bool) -> Fetch {
        {
            let mut memory = self.memory.borrow_mut();
            if let Some(index) = memory.get_index_of(path) {
                let last = memory.len() - 1;
                memory.move_index(index, last);
                return Fetch::Done(memory.get_index(last).map(|(_, texture)| texture.clone()));
            }
        }
        // Already loading for another tile
        let receiver = self.pending.borrow_mut().get_mut(path).map(|waiters| {
            let (sender, receiver) = async_channel::bounded(1);
            waiters.push(sender);
            receiver
        });
        if let Some(receiver) = receiver {
            return Fetch::Done(receiver.recv().await.ok().flatten());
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
            Some(texture)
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
        let Some(texture) = texture else {
            return Fetch::Skipped;
        };
        for waiter in waiters {
            let _ = waiter.try_send(texture.clone());
        }
        let Some(texture) = texture else {
            return Fetch::Done(None);
        };
        let mut memory = self.memory.borrow_mut();
        // The least recently used go first
        let mut bytes = self.memory_bytes.get() + texture_bytes(&texture);
        while bytes > MEMORY_LIMIT
            && let Some((_, old)) = memory.shift_remove_index(0)
        {
            bytes = bytes.saturating_sub(texture_bytes(&old));
        }
        if let Some(old) = memory.insert(path.to_path_buf(), texture.clone()) {
            bytes = bytes.saturating_sub(texture_bytes(&old));
        }
        self.memory_bytes.set(bytes);
        Fetch::Done(Some(texture))
    }
}

/// A thumbnail, or none as it was no longer wanted when its turn came
enum Fetch {
    Done(Option<gdk::Texture>),
    Skipped,
}

/// Gives the tiles shown in `widget` the size `size`
fn resize_tiles(widget: &gtk::Widget, size: i32) {
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if widget.has_css_class("gallery-tile-picture") {
            widget.set_size_request(size, size);
            if let Some(picture) = widget.next_sibling().and_downcast::<gtk::Picture>() {
                sharpen(&picture, size);
            }
        } else {
            resize_tiles(&widget, size);
        }
        child = widget.next_sibling();
    }
}

/// Whether part of `widget` shows in its scrolled view
fn on_screen(widget: &impl IsA<gtk::Widget>) -> bool {
    if !widget.is_mapped() {
        return false;
    }
    let Some(scroll) = widget.ancestor(gtk::ScrolledWindow::static_type()) else {
        return true;
    };
    let Some(bounds) = widget.compute_bounds(&scroll).filter(|b| b.width() > 0.) else {
        return false;
    };
    bounds.y() + bounds.height() > 0. && bounds.y() < scroll.height() as f32
}

/// Sharpens the tiles in `widget` that are on screen, when they are big
fn sharpen_tiles(widget: &gtk::Widget, size: i32) {
    // Small tiles never need it, so the walk is skipped
    if size * widget.scale_factor() <= THUMB_SIZE / 2 {
        return;
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if widget.has_css_class("gallery-tile-picture") {
            if let Some(picture) = widget.next_sibling().and_downcast::<gtk::Picture>() {
                sharpen(&picture, size);
            }
        } else {
            sharpen_tiles(&widget, size);
        }
        child = widget.next_sibling();
    }
}

/// Swaps the thumbnail in `picture` for a larger one when its tile of
/// `size` shows it larger than it has pixels for
fn sharpen(picture: &gtk::Picture, size: i32) {
    let Some(texture) = picture.paintable().and_downcast::<gdk::Texture>() else {
        return;
    };
    let (width, height) = (texture.width(), texture.height());
    // A small photo has no larger thumbnail, and a large one is as sharp
    // as it gets
    if width.max(height) < THUMB_SIZE || width.max(height) >= SHARP_SIZE {
        return;
    }
    // The tile's size once laid out, else the square it asked for
    let (tile_width, tile_height) = match (picture.width(), picture.height()) {
        (w, h) if w > 0 && h > 0 => (f64::from(w), f64::from(h)),
        _ => (f64::from(size), f64::from(size)),
    };
    // How much the thumbnail is enlarged: filling crops to the tighter side,
    // a whole photo fits the looser one
    let (x, y) = (tile_width / f64::from(width), tile_height / f64::from(height));
    let enlarged = if picture.content_fit() == gtk::ContentFit::Contain { x.min(y) } else { x.max(y) };
    // Tiles off screen wait until scrolled to, as large thumbnails take
    // four times the memory
    if enlarged * f64::from(picture.scale_factor()) <= 1. / 0.9 || !on_screen(picture) {
        return;
    }
    let path = PathBuf::from(picture.widget_name().as_str());
    if crate::widgets::image_page::is_video(&gio::File::for_path(&path)) {
        return;
    }
    let weak = picture.downgrade();
    glib::spawn_future_local(async move {
        let Some(texture) = Thumbnails::shared().sharp(&path).await else {
            return;
        };
        if let Some(picture) = weak.upgrade()
            && *picture.widget_name() == *path.to_string_lossy()
        {
            picture.set_paintable(Some(&texture));
        }
    });
}

fn cache_file(dir: &Path, uri: &str) -> PathBuf {
    let hash = glib::compute_checksum_for_string(glib::ChecksumType::Md5, uri)
        .map(|x| x.to_string())
        .unwrap_or_default();
    dir.join(format!("{hash}.png"))
}

/// A thumbnail of `path` of 256 pixels, from a cache when it is newer than
/// the file, else made and kept in Blick's cache
pub async fn cached_thumbnail(path: PathBuf) -> Option<gdk::Texture> {
    Thumbnails::shared().get(&path, || true).await
}

/// The poster of a film or show: a picture file beside it, one from the
/// internet, the cover inside the video file, or else the brightest of a few
/// frames; kept in a cache
async fn poster(video: PathBuf, title: String, duration: Option<u32>, show: bool) -> Option<gdk::Texture> {
    let file = gio::File::for_path(&video);
    let key = format!("{}{}", file.uri(), if show { "#show" } else { "" });
    // A new folder: the old one kept black frames for posters
    let cached = cache_file(&glib::user_cache_dir().join("blick").join("posters-2"), &key);
    let source = video.clone();
    let target = cached.clone();
    let local = gio::spawn_blocking(move || {
        if let Ok(texture) = gdk::Texture::from_filename(&target) {
            return Some(texture);
        }
        library::poster_files(&source, show)
            .into_iter()
            .find(|candidate| candidate.is_file())
            .and_then(|candidate| gdk::Texture::from_filename(candidate).ok())
    })
    .await
    .ok()
    .flatten();
    if let Some(texture) = local {
        return Some(texture);
    }

    let online = if show {
        match crate::media_info::show(&title).await.and_then(|show| show.poster) {
            Some(url) => crate::media_info::image(&url).await,
            None => None,
        }
    } else {
        match crate::media_info::movie_poster(&title, library::movie_year(&video)).await {
            Some(url) => crate::media_info::image(&url).await,
            None => None,
        }
    };
    let texture = match online {
        Some(texture) => texture,
        None => {
            let source = video.clone();
            let embedded = gio::spawn_blocking(move || library::embedded_cover(&source))
                .await
                .ok()
                .flatten()
                .and_then(|bytes| gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)).ok());
            match embedded {
                Some(texture) => texture,
                // A frame is not kept, so a poster found later replaces it
                None => return brightest_frame(&file, duration).await,
            }
        }
    };
    let saved = texture.clone();
    gio::spawn_blocking(move || {
        if let Some(dir) = cached.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = saved.save_to_png(&cached);
    });
    Some(texture)
}

/// Of frames a tenth, a quarter and a third of the way in, the brightest,
/// as the first minutes are often black titles
async fn brightest_frame(file: &gio::File, duration: Option<u32>) -> Option<gdk::Texture> {
    let length = duration.unwrap_or(600).max(10);
    let mut best: Option<(f64, gdk::Texture)> = None;
    for part in [10, 4, 3] {
        let at = gst::ClockTime::from_seconds((length / part) as u64);
        let Ok(texture) = crate::widgets::video_player::video_frame(file, Some(at), 480).await else {
            continue;
        };
        let light = brightness(&texture);
        if best.as_ref().is_none_or(|(best, _)| light > *best) {
            best = Some((light, texture));
        }
        // Bright enough: no need to look further
        if light > 0.25 {
            break;
        }
    }
    best.map(|(_, texture)| texture)
}

/// How light `texture` is on average, from 0 to 1, from a sample of pixels
fn brightness(texture: &gdk::Texture) -> f64 {
    let (width, height) = (texture.width() as usize, texture.height() as usize);
    if width == 0 || height == 0 {
        return 0.;
    }
    let stride = width * 4;
    let mut pixels = vec![0; stride * height];
    texture.download(&mut pixels, stride);
    let mut total = 0.;
    let mut count = 0.;
    for y in (0..height).step_by(8) {
        for x in (0..width).step_by(8) {
            let i = y * stride + x * 4;
            total += (pixels[i] as f64 * 0.3 + pixels[i + 1] as f64 * 0.6 + pixels[i + 2] as f64 * 0.1) / 255.;
            count += 1.;
        }
    }
    total / count
}

/// A thumbnail through glycin, which reads every format in a sandbox
async fn glycin_thumbnail(file: gio::File, size: i32) -> Option<gdk::Texture> {
    let mut image = glycin::Loader::new(file).load().await.ok()?;
    image
        .specific_frame(glycin::FrameRequest::new().scale(size as u32, size as u32))
        .await
        .ok()
        .map(|frame| frame.texture())
}

/// A thumbnail of a JPEG or PNG photo made in this process: JPEGs are read
/// at a fraction of their size, so this is many times faster than a full
/// read, and needs a fraction of the memory
async fn quick_thumbnail(path: PathBuf, size: i32) -> Option<gdk::Texture> {
    let heif = path.extension().is_some_and(|x| x.eq_ignore_ascii_case("heic") || x.eq_ignore_ascii_case("heif"));
    // The small copy inside a HEIC photo is too small for a large thumbnail
    if heif && size > THUMB_SIZE {
        return None;
    }
    let (bytes, width, height, stride, alpha) = gio::spawn_blocking(move || {
        let small = if heif { heif_thumbnail(&path) } else { small_jpeg(&path, size) };
        let pixbuf = match small {
            Some(pixbuf) => {
                let scale = (f64::from(size) / f64::from(pixbuf.width().max(pixbuf.height()))).min(1.);
                let w = ((f64::from(pixbuf.width()) * scale).round() as i32).max(1);
                let h = ((f64::from(pixbuf.height()) * scale).round() as i32).max(1);
                pixbuf.scale_simple(w, h, gtk::gdk_pixbuf::InterpType::Bilinear)?
            }
            // A HEIC photo without a small copy is left to glycin
            None if heif => return None,
            None => {
                let pixbuf =
                    gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(&path, size, size, true).ok()?;
                pixbuf.apply_embedded_orientation().unwrap_or(pixbuf)
            }
        };
        Some((
            pixbuf.read_pixel_bytes(),
            pixbuf.width(),
            pixbuf.height(),
            pixbuf.rowstride() as usize,
            pixbuf.has_alpha(),
        ))
    })
    .await
    .ok()
    .flatten()?;
    let format = if alpha {
        gdk::MemoryFormat::R8g8b8a8
    } else {
        gdk::MemoryFormat::R8g8b8
    };
    Some(gdk::MemoryTexture::new(width, height, format, &bytes, stride).upcast())
}

/// A JPEG read by zune-jpeg, many times faster than through glycin, and
/// averaged down to between one and two times a thumbnail's size, turned upright
fn small_jpeg(path: &Path, size: i32) -> Option<gtk::gdk_pixbuf::Pixbuf> {
    if !path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("jpg") || x.eq_ignore_ascii_case("jpeg"))
    {
        return None;
    }
    // A full photo takes tens of megabytes while it is read, so at most two
    // at a time
    static READING: (std::sync::Mutex<usize>, std::sync::Condvar) =
        (std::sync::Mutex::new(0), std::sync::Condvar::new());
    struct Turn;
    impl Drop for Turn {
        fn drop(&mut self) {
            *READING.0.lock().unwrap() -= 1;
            READING.1.notify_one();
        }
    }
    let _turn = {
        let mut reading = READING
            .1
            .wait_while(READING.0.lock().unwrap(), |reading| *reading >= 2)
            .unwrap();
        *reading += 1;
        Turn
    };
    let data = std::fs::read(path).ok()?;
    let options = zune_core::options::DecoderOptions::default()
        .jpeg_set_out_colorspace(zune_core::colorspace::ColorSpace::RGB);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(zune_core::bytestream::ZCursor::new(&data), options);
    let pixels = decoder.decode().ok()?;
    let (width, height) = decoder.dimensions()?;
    if pixels.len() < width * height * 3 {
        return None;
    }
    // Each block of step × step pixels becomes one
    let mut step = 1;
    while width.max(height) / (step * 2) >= size as usize {
        step *= 2;
    }
    let (w, h) = (width / step, height / step);
    let mut small = vec![0_u8; w * h * 3];
    let mut sums = vec![0_u32; w * 3];
    for y in 0..h {
        sums.fill(0);
        for row in y * step..(y + 1) * step {
            let line = &pixels[row * width * 3..][..w * step * 3];
            for (x, block) in line.chunks_exact(step * 3).enumerate() {
                for pixel in block.chunks_exact(3) {
                    sums[x * 3] += u32::from(pixel[0]);
                    sums[x * 3 + 1] += u32::from(pixel[1]);
                    sums[x * 3 + 2] += u32::from(pixel[2]);
                }
            }
        }
        let count = (step * step) as u32;
        for (out, sum) in small[y * w * 3..][..w * 3].iter_mut().zip(&sums) {
            *out = (sum / count) as u8;
        }
    }
    drop(pixels);
    let pixbuf = gtk::gdk_pixbuf::Pixbuf::from_bytes(
        &glib::Bytes::from_owned(small),
        gtk::gdk_pixbuf::Colorspace::Rgb,
        false,
        8,
        w as i32,
        h as i32,
        w as i32 * 3,
    );
    if let Some(orientation) = decoder.exif().and_then(|exif| exif_orientation(exif)) {
        pixbuf.set_option("orientation", &orientation.to_string());
    }
    Some(pixbuf.apply_embedded_orientation().unwrap_or(pixbuf))
}

/// The small copy that phones and cameras keep inside a HEIC photo, read
/// with libheif: a fraction of the time of reading the whole photo. None
/// when there is none, or it is too small for a sharp thumbnail.
fn heif_thumbnail(path: &Path) -> Option<gtk::gdk_pixbuf::Pixbuf> {
    use libheif_rs::{ColorSpace, HeifContext, LibHeif, RgbChroma};
    static LIBHEIF: std::sync::LazyLock<LibHeif> = std::sync::LazyLock::new(LibHeif::new);
    let context = HeifContext::read_from_file(path.to_str()?).ok()?;
    let primary = context.primary_image_handle().ok()?;
    let mut ids = vec![0; primary.number_of_thumbnails()];
    let count = primary.thumbnail_ids(&mut ids);
    let thumbnail = ids[..count]
        .iter()
        .filter_map(|id| primary.thumbnail(*id).ok())
        .filter(|handle| handle.width().max(handle.height()) >= 200)
        .max_by_key(|handle| handle.width() * handle.height())?;
    // Turned as the photo is, by the rotation the file gives
    let image = LIBHEIF
        .decode(&thumbnail, ColorSpace::Rgb(RgbChroma::Rgb), None)
        .ok()?;
    let plane = image.planes().interleaved?;
    let (width, height) = (plane.width as usize, plane.height as usize);
    let rgb: Vec<u8> = (0..height)
        .flat_map(|y| plane.data[y * plane.stride..][..width * 3].iter().copied())
        .collect();
    Some(gtk::gdk_pixbuf::Pixbuf::from_bytes(
        &glib::Bytes::from_owned(rgb),
        gtk::gdk_pixbuf::Colorspace::Rgb,
        false,
        8,
        width as i32,
        height as i32,
        width as i32 * 3,
    ))
}

/// The orientation tag of EXIF data, 1 to 8
fn exif_orientation(data: &[u8]) -> Option<u16> {
    let data = data.strip_prefix(b"Exif\0\0").unwrap_or(data);
    let little = match data.get(0..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |i: usize| -> Option<u16> {
        let b: [u8; 2] = data.get(i..i + 2)?.try_into().ok()?;
        Some(if little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    };
    let u32_at = |i: usize| -> Option<u32> {
        let b: [u8; 4] = data.get(i..i + 4)?.try_into().ok()?;
        Some(if little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    };
    let ifd = u32_at(4)? as usize;
    let count = usize::from(u16_at(ifd)?);
    (0..count).find_map(|n| {
        let entry = ifd + 2 + n * 12;
        (u16_at(entry)? == 0x112).then(|| u16_at(entry + 8)).flatten()
    })
    .filter(|orientation| (1..=8).contains(orientation))
}

/// A thumbnail of `path`, from a cache when it is newer than the file
async fn load(path: PathBuf) -> Option<gdk::Texture> {
    load_sized(path, THUMB_SIZE).await
}

/// A thumbnail of `path` with a longest side of `size`: `THUMB_SIZE` or
/// `SHARP_SIZE`
async fn load_sized(path: PathBuf, size: i32) -> Option<gdk::Texture> {
    let file = gio::File::for_path(&path);
    let uri = file.uri().to_string();
    let cache = glib::user_cache_dir();
    let own_png = own_thumbnail_sized(&uri, true, size);
    let mut candidates = vec![own_thumbnail_sized(&uri, false, size), own_png.clone()];
    // GNOME's thumbnails of videos have film-strip edges drawn on, so videos
    // use Blick's own frames only; and its comic covers keep their margins
    if !crate::widgets::image_page::is_video(&file) && !crate::comic::is_comic(&path) {
        // GNOME's own, at the same size or larger
        if size <= THUMB_SIZE {
            candidates.insert(0, cache_file(&cache.join("thumbnails").join("x-large"), &uri));
        }
        candidates.insert(1.min(candidates.len()), cache_file(&cache.join("thumbnails").join("xx-large"), &uri));
    }
    let source = path.clone();
    let found = gio::spawn_blocking(move || {
        let modified = std::fs::metadata(&source).and_then(|m| m.modified()).ok();
        candidates.into_iter().find_map(|candidate| {
            let cached = std::fs::metadata(&candidate).and_then(|m| m.modified()).ok()?;
            if modified.is_some_and(|modified| cached < modified) {
                return None;
            }
            gdk::Texture::from_filename(&candidate).ok().map(|texture| (candidate, texture))
        })
    })
    .await
    .ok()
    .flatten();
    if let Some((candidate, texture)) = found {
        // Older versions kept PNGs, and photos glycin read at full size
        if candidate == own_png {
            return Some(shrink_and_save(texture, uri, true, size).await);
        }
        return Some(texture);
    }

    // A cloud photo not downloaded: the server's preview
    if crate::cloud::is_missing(&path) {
        let bytes = crate::cloud::preview(&path).await?;
        let texture = match gdk::Texture::from_bytes(&bytes) {
            Ok(texture) => texture,
            Err(_) => glycin::Loader::new_bytes(bytes).load().await.ok()?.next_frame().await.ok()?.texture(),
        };
        return Some(shrink_and_save(texture, uri, false, size).await);
    }

    // A comic: its first page
    if crate::comic::is_comic(&path) {
        let source = path.clone();
        let bytes = gio::spawn_blocking(move || crate::comic::cover(&source)).await.ok().flatten()?;
        let bytes = glib::Bytes::from_owned(bytes);
        let texture = match gdk::Texture::from_bytes(&bytes) {
            Ok(texture) => texture,
            Err(_) => glycin::Loader::new_bytes(bytes).load().await.ok()?.next_frame().await.ok()?.texture(),
        };
        let texture = trim_margin(texture).await;
        return Some(shrink_and_save(texture, uri, false, size).await);
    }

    let extension = path
        .extension()
        .map(|x| x.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let video = crate::widgets::image_page::is_video(&file);
    let texture = if video {
        crate::widgets::video_player::video_frame(&file, None, VIDEO_THUMB_SIZE as u32).await.ok()?
    } else if matches!(extension.as_str(), "jpg" | "jpeg" | "png" | "heic" | "heif") {
        match quick_thumbnail(path.clone(), size).await {
            Some(texture) => texture,
            None => glycin_thumbnail(file, size).await?,
        }
    } else {
        glycin_thumbnail(file, size).await?
    };
    let size = if video { VIDEO_THUMB_SIZE } else { size };
    Some(shrink_and_save(texture, uri, false, size).await)
}

/// `texture` without the plain margin around it, as scanned covers have
async fn trim_margin(texture: gdk::Texture) -> gdk::Texture {
    let (width, height) = (texture.width() as usize, texture.height() as usize);
    let mut downloader = gdk::TextureDownloader::new(&texture);
    downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (bytes, stride) = downloader.download_bytes();
    let cut = gio::spawn_blocking(move || {
        let pixel = |x: usize, y: usize| &bytes[y * stride + x * 4..][..3];
        let margin = pixel(0, 0).to_vec();
        let plain = |p: &[u8]| p.iter().zip(&margin).all(|(a, b)| a.abs_diff(*b) <= 28);
        let row_plain = |y: usize| (0..width).step_by(3).all(|x| plain(pixel(x, y)));
        let column_plain = |x: usize| (0..height).step_by(3).all(|y| plain(pixel(x, y)));
        // At most a sixth of each side is margin
        let (most_x, most_y) = (width / 6, height / 6);
        let top = (0..most_y).take_while(|y| row_plain(*y)).count();
        let bottom = (0..most_y).take_while(|y| row_plain(height - 1 - y)).count();
        let left = (0..most_x).take_while(|x| column_plain(*x)).count();
        let right = (0..most_x).take_while(|x| column_plain(width - 1 - x)).count();
        if top + bottom + left + right == 0 {
            return None;
        }
        let (w, h) = (width - left - right, height - top - bottom);
        let mut out = Vec::with_capacity(w * h * 4);
        for y in top..top + h {
            out.extend_from_slice(&bytes[y * stride + left * 4..][..w * 4]);
        }
        Some((out, w, h))
    })
    .await
    .ok()
    .flatten();
    match cut {
        Some((out, w, h)) => gdk::MemoryTexture::new(
            w as i32,
            h as i32,
            gdk::MemoryFormat::R8g8b8a8,
            &glib::Bytes::from_owned(out),
            w * 4,
        )
        .upcast(),
        None => texture,
    }
}

/// Blick's own cached thumbnail of `uri`: a JPEG, or a PNG when it has
/// see-through parts
fn own_thumbnail(uri: &str, png: bool) -> PathBuf {
    own_thumbnail_sized(uri, png, THUMB_SIZE)
}

/// Where the JPEG thumbnail of the file at `path` is kept, if it is made
fn thumbnail_file(path: &Path) -> PathBuf {
    own_thumbnail(&gio::File::for_path(path).uri(), false)
}

/// As `own_thumbnail`, for a thumbnail of `size`
fn own_thumbnail_sized(uri: &str, png: bool, size: i32) -> PathBuf {
    // A new name, as older versions kept them smaller
    let key = if size > THUMB_SIZE { format!("{uri}#x-large") } else { format!("{uri}#large") };
    let path = cache_file(&glib::user_cache_dir().join("blick").join("thumbnails"), &key);
    if png { path } else { path.with_extension("jpg") }
}

/// `texture` made no larger than a thumbnail, as glycin may read a photo at
/// full size, and kept in Blick's cache: as a JPEG, a fraction of the size
/// of a PNG, unless it has see-through parts. `from_png` is set for a PNG
/// already in the cache, which is replaced only when that saves space.
async fn shrink_and_save(texture: gdk::Texture, uri: String, from_png: bool, size: i32) -> gdk::Texture {
    let (width, height) = (texture.width(), texture.height());
    let mut downloader = gdk::TextureDownloader::new(&texture);
    downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (bytes, stride) = downloader.download_bytes();
    let jpeg = own_thumbnail_sized(&uri, false, size);
    let png = own_thumbnail_sized(&uri, true, size);
    let small = gio::spawn_blocking(move || {
        use gtk::gdk_pixbuf::{Colorspace, InterpType, Pixbuf};
        let alpha = bytes
            .chunks(stride)
            .any(|row| row[..width as usize * 4].chunks_exact(4).any(|pixel| pixel[3] < 255));
        let pixbuf = Pixbuf::from_bytes(&bytes, Colorspace::Rgb, true, 8, width, height, stride as i32);
        let scale = (f64::from(size) / f64::from(width.max(height))).min(1.);
        let shrunk = scale < 1.;
        let pixbuf = if shrunk {
            let w = ((f64::from(width) * scale).round() as i32).max(1);
            let h = ((f64::from(height) * scale).round() as i32).max(1);
            pixbuf.scale_simple(w, h, InterpType::Bilinear)?
        } else {
            pixbuf
        };
        if !(from_png && alpha && !shrunk) {
            if let Some(dir) = jpeg.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let saved = if alpha {
                pixbuf.savev(&png, "png", &[])
            } else {
                // gdk-pixbuf saves a JPEG with an alpha channel in grey
                let (w, h, stride) = (pixbuf.width() as usize, pixbuf.height() as usize, pixbuf.rowstride() as usize);
                let bytes = pixbuf.read_pixel_bytes();
                let rgb: Vec<u8> = (0..h)
                    .flat_map(|y| bytes[y * stride..][..w * 4].chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]))
                    .collect();
                Pixbuf::from_bytes(&glib::Bytes::from_owned(rgb), Colorspace::Rgb, false, 8, w as i32, h as i32, w as i32 * 3)
                    .savev(&jpeg, "jpeg", &[("quality", "85")])
            };
            if saved.is_ok() && !alpha {
                let _ = std::fs::remove_file(&png);
            }
        }
        shrunk.then(|| {
            (
                pixbuf.read_pixel_bytes(),
                pixbuf.width(),
                pixbuf.height(),
                pixbuf.rowstride() as usize,
            )
        })
    })
    .await
    .ok()
    .flatten();
    match small {
        Some((bytes, width, height, stride)) => {
            gdk::MemoryTexture::new(width, height, gdk::MemoryFormat::R8g8b8a8, &bytes, stride).upcast()
        }
        None => texture,
    }
}

/// Fades `widget` in over `duration` milliseconds, as a picture that has
/// just loaded; at once when animations are off
fn fade_in(widget: &impl IsA<gtk::Widget>, duration: u32) {
    let widget = widget.as_ref();
    widget.set_opacity(0.);
    let target = adw::PropertyAnimationTarget::new(widget, "opacity");
    let animation = adw::TimedAnimation::new(widget, 0., 1., duration, target);
    animation.set_easing(adw::Easing::EaseOutCubic);
    animation.play();
}

/// A grid of year, month, album or place cards
fn setup_card_flow(flow: &gtk::FlowBox) {
    flow.set_selection_mode(gtk::SelectionMode::None);
    flow.set_homogeneous(true);
    flow.set_valign(gtk::Align::Start);
    flow.set_column_spacing(12);
    flow.set_row_spacing(12);
    flow.set_margin_top(10);
    flow.set_margin_bottom(18);
    flow.set_margin_start(18);
    flow.set_margin_end(18);
    flow.set_max_children_per_line(12);
}

fn card_flow() -> gtk::FlowBox {
    let flow = gtk::FlowBox::new();
    setup_card_flow(&flow);
    flow
}


/// Turns a touchpad scroll delta into the way the fingers moved: positive
/// for right or down, with natural scrolling on or off
fn finger_sign(controller: &gtk::EventControllerScroll) -> f64 {
    let identical = controller
        .current_event()
        .and_then(|event| event.downcast::<gdk::ScrollEvent>().ok())
        .is_some_and(|event| event.relative_direction() == gdk::ScrollRelativeDirection::Identical);
    if identical { 1. } else { -1. }
}

/// The logo and name of the cloud account in `dir`: the service, and the
/// user when there are two accounts on it
fn cloud_name(dir: &Path) -> (&'static str, String) {
    let accounts = crate::cloud::accounts();
    let Some(account) = accounts.iter().find(|account| account.dir() == dir) else {
        return ("glance-cloud-symbolic", file_name(dir));
    };
    let same = accounts.iter().filter(|other| other.service == account.service).count();
    let name = if same > 1 { account.title() } else { account.service.name().to_string() };
    (account.service.icon(), name)
}
