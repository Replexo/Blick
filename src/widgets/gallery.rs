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

mod duplicates;
mod files;
mod search;
mod slideshow;
mod thumbnails;
mod watch;

use duplicates::*;
use files::*;
use search::{Query, smart_albums};
pub use thumbnails::*;

/// Tile sizes for the zoom buttons
const TILE_SIZES: [i32; 6] = [64, 96, 136, 184, 248, 320];
/// Space between tiles
const TILE_GAP: i32 = 3;
/// Height of a month's heading in the timeline
const HEADER_HEIGHT: i32 = 52;
/// Width of the posters of films and shows, which are two by three
const POSTER_WIDTH: i32 = 160;
/// Comic covers are larger than film posters, as they are read
const COMIC_WIDTH: i32 = POSTER_WIDTH;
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
    /// An album on a photo server, by `cloud::Album::key`
    ServerAlbum(String),
    /// A search kept as an album, by its name
    Smart(String),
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
    /// E-books and PDFs
    Books,
    Audiobooks,
    /// All photos of a cloud account, by its folder
    Cloud(PathBuf),
    Map,
    Places,
    /// Photos taken in one square of `cell` degrees
    Area { row: i64, column: i64, cell: f64 },
    /// Photos taken in and around one town
    Place(String),
}

impl Source {
    /// Whether it shows comics or books, not photos
    fn is_shelf(&self) -> bool {
        matches!(self, Source::Comics | Source::ComicSeries(_) | Source::Books | Source::Audiobooks)
    }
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
    // Translators: A month and its year, such as "June 2025"; {month} and
    // {year} can change places
    gettext("{month} {year}").replace("{month}", &month_name(month)).replace("{year}", &year.to_string())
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

    mod actions;
    mod albums;
    mod build;
    mod cards;
    mod comics;
    mod grid;
    mod people;
    mod places;
    mod selection;
    mod shows;
    mod sidebar;
    mod swipe;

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
        pub(super) watch: watch::Watch,
        pub(super) slideshow: slideshow::Slideshow,

        pub(super) split: adw::OverlaySplitView,
        /// The grid, or a photo or video opened from it
        pub(super) pages: gtk::Stack,
        pub(super) viewer: crate::widgets::LpShrinkBin,
        pub(super) swipe_animation: RefCell<Option<adw::TimedAnimation>>,
        pub(super) swipe_pointer: Cell<Option<(f64, f64)>>,
        /// The fingers went on the touchpad while the photo was fully open:
        /// a swipe; a scroll begun on the grid before goes on scrolling it
        pub(super) swipe_allowed: Cell<bool>,
        /// The fingers are moving the photo right now
        pub(super) swiping: Cell<bool>,
        /// The photo is on its way back after a swipe let go early
        pub(super) swipe_returning: Cell<bool>,
        /// When the fingers moved, and how far down, to tell a flick
        pub(super) swipe_history: RefCell<Vec<(u32, f64)>>,
        /// The grid is laid out and drawn behind the photo, for a swipe
        pub(super) grid_live: Cell<bool>,
        /// When a photo was clicked, to log how long it took to show
        pub(super) opened_at: Cell<Option<std::time::Instant>>,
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
        pub(super) selection: RefCell<HashSet<PathBuf>>,
        pub(super) selection_bar: gtk::Revealer,
        pub(super) selection_title: gtk::Label,
        pub(super) upload_button: gtk::MenuButton,
        /// Shown once adjustments were copied in the editor
        pub(super) paste_button: gtk::Button,
        /// Cloud photos that are copies of photos here, both ways, for the
        /// library the copies were found in
        /// Whether favourites are compared with the servers now, and
        /// whether they changed meanwhile
        pub(super) syncing_favorites: Cell<bool>,
        pub(super) favorites_changed: Cell<bool>,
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
        /// While towns are looked up
        pub(super) places_asked: Cell<bool>,
        /// The text in photos, for searching
        pub(super) texts: RefCell<crate::photo_text::Texts>,
        /// Keeps the search as a smart album
        pub(super) save_search_button: gtk::Button,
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
        pub(super) comics_title: gtk::Label,
        pub(super) comic_books_title: gtk::Label,
        pub(super) no_location: adw::StatusPage,
        pub(super) reader: crate::widgets::comic_reader::LpComicReader,
        pub(super) book_reader: crate::widgets::book_reader::LpBookReader,
        pub(super) audiobook_player: crate::widgets::audiobook_player::LpAudiobookPlayer,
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
            crate::perf::mark("gallery made");
            // The thumbnail size chosen last time
            self.zoom.set(settings().int("library-zoom").clamp(0, TILE_SIZES.len() as i32 - 1) as usize);
            self.favorites.replace(library::favorites());
            self.archived.replace(library::marked("archive"));
            self.hidden.replace(library::marked("hidden"));
            self.build();
            crate::perf::mark("gallery built");
            // Ready to play a video soon after the gallery shows
            glib::timeout_add_local_once(std::time::Duration::from_secs(2), || {
                crate::widgets::video_player::warm_up();
            });
        }
    }

    impl WidgetImpl for LpGallery {}
    impl BinImpl for LpGallery {}

    impl LpGallery {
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
            crate::perf::after_draw(&*self.obj(), "zoom", std::time::Instant::now());
            let old = self.zoom.get();
            let zoom = (old as i32 + step).clamp(0, TILE_SIZES.len() as i32 - 1) as usize;
            if zoom == old {
                return;
            }
            self.zoom.set(zoom);
            let _ = settings().set_int("library-zoom", zoom as i32);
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
                Source::Smart(name) => Rc::new(self.smart_items(name)),
                _ => self.items.borrow().clone(),
            };
            let query = self.search.text().to_lowercase();
            let words = Query::new(&query);
            let places = self.place_names.borrow();
            let texts = self.texts.borrow();
            let favorites = self.favorites.borrow();
            let hidden = self.hidden.borrow();
            let show_videos = settings().boolean("library-videos");
            // Comics only show on their own pages
            let shelf = match source {
                Source::Comics | Source::ComicSeries(_) => Some(library::Shelf::Comics),
                Source::Books => Some(library::Shelf::Books),
                Source::Audiobooks => Some(library::Shelf::Audiobooks),
                _ => None,
            };
            let series_books: HashSet<PathBuf> = match &source {
                Source::ComicSeries(id) => self.series(id).map(|series| series.books.into_iter().collect()).unwrap_or_default(),
                _ => HashSet::new(),
            };
            // A photo here and its copy in the cloud show once, as the one
            // here, except on the account's own page
            let (copies, originals) = self.copies();
            let server_album = match &source {
                Source::ServerAlbum(key) => crate::cloud::albums().into_iter().find(|album| album.key() == *key),
                _ => None,
            };
            let in_cloud_dirs = |item: &Item, dirs: &HashSet<PathBuf>| {
                let path = originals.get(&item.path).unwrap_or(&item.path);
                path.parent().is_some_and(|dir| dirs.contains(dir))
            };
            let mut shown: Vec<Item> = items
                .iter()
                .filter(|item| {
                    match &source {
                        Source::Device(_) | Source::Trash => true,
                        _ => library::shelf(&item.path) == shelf,
                    }
                })
                .filter(|item| {
                    matches!(source, Source::Cloud(_) | Source::Device(_) | Source::Trash)
                        || !copies.contains_key(&item.path)
                })
                .filter(|item| match &source {
                    Source::Comics | Source::Books | Source::Audiobooks => true,
                    Source::People => false,
                    Source::Person(key) => {
                        self.person_photos.borrow().get(key).is_some_and(|set| in_cloud_dirs(item, set))
                    }
                    Source::ComicSeries(_) => series_books.contains(&item.path),
                    Source::Device(_) | Source::Trash | Source::Duplicates | Source::Smart(_) => true,
                    Source::ServerAlbum(_) => {
                        server_album.as_ref().is_some_and(|album| in_cloud_dirs(item, &album.photos))
                    }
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
                    Source::Place(name) => places.get(&item.path) == Some(name),
                })
                .filter(|item| {
                    words.is_empty()
                        || words.matches(item, places.get(&item.path), texts.get(&item.path))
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
            let searching = !self.search.text().trim().is_empty();
            self.save_search_button.set_visible(searching && source == Source::Library);
            if searching || matches!(source, Source::Smart(_) | Source::Albums) {
                self.look_up_places();
            }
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
            } else if source == Source::Audiobooks {
                self.fill_audiobooks();
            } else if matches!(source, Source::Comics | Source::Books) {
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
                Source::Albums => Some(("albums", self.source_title(&source))),
                Source::Map => Some(("map", gettext("Map"))),
                Source::Places => Some(("places", gettext("Places"))),
                Source::Movies => Some(("posters", gettext("Movies"))),
                Source::Shows => Some(("posters", gettext("TV Shows"))),
                Source::Comics | Source::Books | Source::Audiobooks => Some(("comics", self.source_title(&source))),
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
                sort.set_visible(page.is_none() || matches!(source, Source::Albums | Source::Comics | Source::Books));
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
                let no_album = source == Source::Albums
                    && !self.search.text().trim().is_empty()
                    && self.albums.first_child().is_none();
                if no_album || source.is_shelf() && self.shown().is_empty() {
                    self.show_nothing(&source);
                    return;
                }
                // Without any photo taken with location on, say so
                let empty = matches!(source, Source::Map | Source::Places) && self.shown().is_empty();
                if empty && !self.search.text().is_empty() {
                    self.show_nothing(&source);
                    return;
                }
                self.no_location.set_icon_name(Some(if source == Source::Map {
                    "glance-map-symbolic"
                } else {
                    "glance-places-symbolic"
                }));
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
            let asked = !matches!(source, Source::People | Source::Albums) && !source.is_shelf();
            if searching && asked && self.cloud_searching.get() {
                self.stack.set_visible_child_name("loading");
                return;
            }
            if matches!(source, Source::Album(_) | Source::ServerAlbum(_)) && !searching {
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
                        Source::Books => (
                            "glance-book-symbolic",
                            gettext("No Books"),
                            gettext("EPUB files in your library folders show here, and PDF files in a folder named Books"),
                        ),
                        Source::Audiobooks => (
                            "glance-headphones-symbolic",
                            gettext("No Audiobooks"),
                            gettext("M4B files show here, and folders of sound files in a folder named Audiobooks"),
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
                    library::Kind::Sphere => gettext("360° Photos"),
                    library::Kind::Animated => gettext("Animated"),
                    library::Kind::Raw => gettext("RAW"),
                    library::Kind::MotionPhoto => gettext("Motion Photos"),
                },
                Source::Videos => gettext("Videos"),
                Source::Movies => gettext("Movies"),
                Source::Shows => gettext("TV Shows"),
                Source::Comics => gettext("Comics"),
                Source::Books => gettext("Books"),
                Source::Audiobooks => gettext("Audiobooks"),
                Source::People => gettext("People"),
                Source::Person(key) => self.person_name(key),
                Source::ComicSeries(id) => self.series(id).map_or_else(|| gettext("Comics"), |series| series.name),
                Source::Show(name) | Source::Place(name) | Source::Smart(name) => name.clone(),
                Source::ServerAlbum(key) => crate::cloud::albums()
                    .into_iter()
                    .find(|album| album.key() == *key)
                    .map_or_else(|| gettext("Albums"), |album| album.name),
                Source::Screenshots(_) => gettext("Screenshots"),
                Source::Albums => gettext("All Albums"),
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

        /// Shows `source`, scanning it first when it is a device
        /// Shows `source`, opened from `parent`, which the back button
        /// returns to
        fn show_source_from(&self, source: Source, parent: Source) {
            self.show_source(source);
            self.back_to.replace(Some(parent));
            self.back_button.set_visible(true);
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
            } else if self.pages.visible_child_name().as_deref() == Some("book") {
                self.book_reader.close();
                true
            } else if self.pages.visible_child_name().as_deref() == Some("audiobook") {
                self.audiobook_player.close();
                true
            } else if self.pages.visible_child_name().as_deref() == Some("slideshow") {
                self.close_slideshow();
                true
            } else if self.back_button.is_visible() {
                self.back_button.emit_clicked();
                true
            } else {
                false
            }
        }

        /// Hides the sidebar while a movie, episode, book, comic or audiobook
        /// is open; it comes back on leaving them. Photos and other videos
        /// keep it.
        fn hide_sidebar_for_media(&self) {
            if self.sidebar_before_media.get().is_none() {
                self.sidebar_before_media.set(Some(self.split.shows_sidebar()));
            }
            self.split.set_show_sidebar(false);
        }

        pub(super) fn show_source(&self, source: Source) {
            crate::perf::after_draw(&*self.obj(), &format!("page {}", self.source_title(&source)), std::time::Instant::now());
            if let Some(shown) = self.sidebar_before_media.take() {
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
                    .filter(|item| library::shelf(&item.path).is_none() && !crate::cloud::is_remote(&item.path))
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

        /// Opens `path` with the list shown around it, so the viewer moves
        /// through the album or page instead of the folder
        pub(super) fn open_item(&self, open: &OpenCallback, path: &Path) {
            self.opened_at.set(Some(std::time::Instant::now()));
            // On a device's page, comics are among the photos
            match library::shelf(path) {
                Some(library::Shelf::Audiobooks) => {
                    let item = self.shown().iter().find(|item| item.path == path).cloned();
                    self.open_audiobook(item.map(|item| crate::audiobook::group(&[item])).unwrap_or_default().pop());
                    return;
                }
                Some(_) => {
                    self.open_comic(path, "", vec![path.to_path_buf()]);
                    return;
                }
                None => {}
            }
            let shown: Vec<PathBuf> = self
                .shown()
                .iter()
                .filter(|item| library::shelf(&item.path).is_none())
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
        /// movies and episodes show like in a video player, and without the
        /// sidebar
        fn open_video(&self, path: &Path, list: &[PathBuf]) {
            self.hide_sidebar_for_media();
            if let Some(open) = self.open.borrow().as_ref() {
                open(path, list, false);
            }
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
                    Some(&gettext("Hidden photos and videos open only with this passcode.")),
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
            // Typing goes into the name, not to the search behind
            entry.grab_focus();
        }

        pub(super) fn toast(&self, text: &str) {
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

/// Makes the thumbnails of `missing` one after another, until a newer run
/// takes over; the `second` of two such rows of work rests on battery
async fn make_thumbnails(
    missing: Rc<RefCell<std::vec::IntoIter<PathBuf>>>,
    obj: glib::WeakRef<LpGallery>,
    generation: u32,
    // On battery only one makes thumbnails
    extra: bool,
) {
    while !(extra && on_battery()) {
        let next = missing.borrow_mut().next();
        let Some(path) = next else {
            return;
        };
        // Waits while thumbnails for the screen are loading
        while !Thumbnails::shared().idle() {
            glib::timeout_future(std::time::Duration::from_millis(500)).await;
        }
        if obj.upgrade().is_none_or(|obj| obj.imp().warm_generation.get() != generation) {
            return;
        }
        let _ = load(path).await;
        // A pause, so the app stays quick to respond
        glib::timeout_future(std::time::Duration::from_millis(30)).await;
    }
}

/// Whether the computer runs on its battery; a mouse's battery is not it
fn on_battery() -> bool {
    let Ok(supplies) = std::fs::read_dir("/sys/class/power_supply") else {
        return false;
    };
    supplies.flatten().any(|supply| {
        let read = |name: &str| std::fs::read_to_string(supply.path().join(name)).unwrap_or_default();
        read("type").trim() == "Battery" && read("scope").trim() != "Device" && read("status").trim() == "Discharging"
    })
}

fn file_name(path: &Path) -> String {
    library::folder_name(path)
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

    /// Back from a photo or video to the grid
    pub fn show_grid(&self) {
        let imp = self.imp();
        // At the photo looked at last
        if self.shows_viewer() {
            imp.ready_grid();
        }
        imp.grid_live.set(false);
        imp.pages.set_visible_child_name("grid");
        // The photo left goes from memory, once it has shrunk back into
        // its thumbnail
        let gallery = self.downgrade();
        glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
            let Some(gallery) = gallery.upgrade() else { return };
            let imp = gallery.imp();
            if imp.pages.visible_child_name().as_deref() != Some("viewer")
                && let Some(window) = imp.viewer.child().and_downcast::<crate::widgets::LpImageWindow>()
            {
                window.image_view().unload();
            }
        });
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
        if let Some(shown) = imp.sidebar_before_media.take() {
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
        self.mark_favorites(&[path.to_path_buf()], favorite);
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
            self.mount_network_folders();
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
                let scanned = gio::spawn_blocking(move || library::scan(&known)).await;
                obj.imp().watch.scanned.set(Some(std::time::Instant::now()));
                obj.scan_done(scanned.ok());
                // Photos added or removed in the cloud since
                if crate::cloud::sync(false).await {
                    obj.load();
                } else {
                    // Marks may have changed there all the same
                    obj.sync_favorites();
                }
            }
        ));
    }

    /// Shows what a scan found, and starts the work that waits for it
    fn scan_done(&self, scanned: Option<Vec<Item>>) {
        let imp = self.imp();
        imp.scanning.set(false);
        if imp.rescan_pending.replace(false) {
            self.load();
        }
        let known = imp.items.borrow().clone();
        match scanned {
            Some(scanned) if *known != scanned => {
                // Files written over have another picture now
                let times: HashMap<&Path, i64> =
                    known.iter().map(|item| (item.path.as_path(), item.modified)).collect();
                for item in &scanned {
                    if times.get(item.path.as_path()).is_some_and(|time| *time != item.modified) {
                        Thumbnails::shared().forget(&item.path);
                    }
                }
                imp.items.replace(Rc::new(scanned));
                imp.fill_sidebar();
                imp.refresh();
                self.warm_thumbnails();
                self.read_texts();
                self.back_up();
            }
            _ => {
                if known.is_empty() {
                    imp.refresh();
                }
                // Once a run also when nothing changed
                if imp.warm_generation.get() == 0 {
                    self.warm_thumbnails();
                    self.read_texts();
                    self.back_up();
                }
            }
        }
        if !crate::cloud::accounts().is_empty() {
            self.sync_favorites();
        }
        self.read_stars();
        self.watch_folders();
        // What changed while this scan went on
        self.read_changed();
    }

    /// Marks `paths` as favourites or not: here, in their copies on the
    /// servers, and in XMP files when the user wants those
    fn mark_favorites(&self, paths: &[PathBuf], favorite: bool) {
        let imp = self.imp();
        let (copies, originals) = imp.copies();
        {
            let mut favorites = imp.favorites.borrow_mut();
            for path in paths {
                for path in [Some(path), copies.get(path), originals.get(path)].into_iter().flatten() {
                    if favorite {
                        favorites.insert(path.clone());
                    } else {
                        favorites.remove(path);
                    }
                }
            }
            library::save_favorites(&favorites);
        }
        self.write_stars(paths, favorite);
        self.sync_favorites();
    }

    fn write_stars(&self, paths: &[PathBuf], favorite: bool) {
        if !settings().boolean("favorites-in-xmp") {
            return;
        }
        let paths: Vec<PathBuf> = paths.iter().filter(|path| !crate::cloud::is_remote(path)).cloned().collect();
        gio::spawn_blocking(move || {
            for path in paths {
                if let Err(err) = crate::xmp::set_favorite(&path, favorite) {
                    tracing::warn!("Could not write the XMP file of {}: {err}", path.display());
                }
            }
        });
    }

    /// Takes photos with five stars in their XMP file as favourites
    fn read_stars(&self) {
        if !settings().boolean("favorites-in-xmp") {
            return;
        }
        let imp = self.imp();
        let paths: Vec<PathBuf> = {
            let favorites = imp.favorites.borrow();
            imp.items
                .borrow()
                .iter()
                .map(|item| &item.path)
                .filter(|path| !crate::cloud::is_remote(path) && !favorites.contains(*path))
                .cloned()
                .collect()
        };
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let found = gio::spawn_blocking(move || crate::xmp::favorites(paths)).await.unwrap_or_default();
                if !found.is_empty() {
                    obj.mark_favorites(&found, true);
                    obj.imp().refresh();
                }
            }
        ));
    }

    /// Makes favourites the same here and on the servers
    fn sync_favorites(&self) {
        let imp = self.imp();
        if crate::cloud::accounts().is_empty() {
            return;
        }
        imp.favorites_changed.set(true);
        if imp.syncing_favorites.replace(true) {
            return;
        }
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let imp = obj.imp();
                while imp.favorites_changed.replace(false) {
                    let (copies, originals) = imp.copies();
                    let favorites = imp.favorites.borrow().clone();
                    let changes = crate::cloud::sync_favorites(favorites, originals).await;
                    if changes.is_empty() {
                        continue;
                    }
                    let mut stars: HashMap<bool, Vec<PathBuf>> = HashMap::new();
                    {
                        let mut favorites = imp.favorites.borrow_mut();
                        for (path, favorite) in changes {
                            let here = copies.get(&path).cloned();
                            stars.entry(favorite).or_default().extend(here.clone());
                            for path in std::iter::once(path).chain(here) {
                                if favorite {
                                    favorites.insert(path);
                                } else {
                                    favorites.remove(&path);
                                }
                            }
                        }
                        library::save_favorites(&favorites);
                    }
                    for (favorite, paths) in stars {
                        obj.write_stars(&paths, favorite);
                    }
                    imp.refresh();
                }
                imp.syncing_favorites.set(false);
            }
        ));
    }

    /// Connects the folders on the network, then looks for photos in them
    fn mount_network_folders(&self) {
        for uri in settings().strv("network-folders") {
            let file = gio::File::for_uri(&uri);
            // Connected already
            if file.path().is_some_and(|path| path.is_dir()) {
                continue;
            }
            let window = self.root().and_downcast::<gtk::Window>();
            let operation = gtk::MountOperation::new(window.as_ref());
            file.mount_enclosing_volume(
                gio::MountMountFlags::NONE,
                Some(&operation),
                gio::Cancellable::NONE,
                glib::clone!(
                    #[weak(rename_to = obj)]
                    self,
                    #[strong]
                    uri,
                    move |result| match result {
                        Ok(()) => obj.rescan(),
                        Err(err) => tracing::warn!("Could not connect {uri}: {err}"),
                    }
                ),
            );
        }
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
                    && library::shelf(&item.path).is_none()
                    && !hidden.contains(&item.path)
            })
            .map(|item| (item.path.clone(), Some(thumbnail_file(&item.path))))
            .collect();
        glib::spawn_future_local(crate::cloud::back_up(paths));
    }

    /// Makes the thumbnails the library lacks while the app is idle, two at
    /// a time or one on battery, and only while no thumbnail is wanted on
    /// screen, so later scrolling finds them ready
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
                let missing = Rc::new(RefCell::new(missing.into_iter()));
                // As many at once as thumbnails for the screen are made
                let others: Vec<_> = (1..thumbnails::parallel_thumbnails())
                    .map(|_| glib::spawn_future_local(make_thumbnails(missing.clone(), obj.clone(), generation, true)))
                    .collect();
                make_thumbnails(missing, obj.clone(), generation, false).await;
                for other in others {
                    let _ = other.await;
                }
                if !current() {
                    return;
                }
            }
        });
    }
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
