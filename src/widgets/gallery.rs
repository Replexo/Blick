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
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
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
    Videos,
    Screenshots(PathBuf),
    Folder(PathBuf),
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
        pub(super) sidebar: gtk::ListBox,
        pub(super) sources: RefCell<Vec<Source>>,
        pub(super) switcher: adw::ToggleGroup,
        pub(super) stack: gtk::Stack,
        pub(super) years: gtk::FlowBox,
        pub(super) months: gtk::FlowBox,
        pub(super) rows: RefCell<Option<gio::ListStore>>,
        pub(super) list: RefCell<Option<gtk::ListView>>,
        pub(super) scroller: gtk::Box,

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
                        imp.source.replace(Some(source));
                        imp.refresh();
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
            let sidebar_scroll = gtk::ScrolledWindow::new();
            sidebar_scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
            sidebar_scroll.set_child(Some(&self.sidebar));
            let sidebar_header = adw::HeaderBar::new();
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

            let header = adw::HeaderBar::new();
            header.pack_start(&sidebar_toggle);
            header.pack_start(&zoom);
            header.set_title_widget(Some(&self.switcher));
            header.pack_end(&menu_button);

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

            self.stack.add_named(&loading, Some("loading"));
            self.stack.add_named(&empty, Some("empty"));
            self.stack.add_named(&years_scroll, Some("years"));
            self.stack.add_named(&months_scroll, Some("months"));
            self.stack.add_named(&all, Some("all"));
            self.stack.set_transition_type(gtk::StackTransitionType::Crossfade);

            let content = adw::ToolbarView::new();
            content.add_top_bar(&header);
            content.set_content(Some(&self.stack));

            let split = &self.split;
            split.set_sidebar(Some(&sidebar_view));
            split.set_content(Some(&content));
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

        /// The items of the chosen sidebar entry
        fn shown(&self) -> Vec<Item> {
            let items = self.items.borrow().clone();
            let source = self.source.borrow().clone().unwrap_or(Source::Library);
            items
                .iter()
                .filter(|item| match &source {
                    Source::Library => true,
                    Source::Videos => item.video,
                    Source::Screenshots(dir) | Source::Folder(dir) => item.path.starts_with(dir),
                })
                .cloned()
                .collect()
        }

        pub(super) fn refresh(&self) {
            if self.items.borrow().is_empty() {
                self.stack.set_visible_child_name("empty");
                return;
            }
            self.fill_cards();
            self.fill_rows();
            self.show_view();
        }

        fn show_view(&self) {
            if self.items.borrow().is_empty() {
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
                let card = self.card(list[0], &year.to_string(), list.len(), 248);
                card.connect_clicked(glib::clone!(
                    #[weak]
                    obj,
                    move |_| {
                        obj.imp().switcher.set_active_name(Some("all"));
                        obj.imp().scroll_to_year(year);
                    }
                ));
                self.years.append(&card);
            }
            for ((year, month), list) in months {
                let card = self.card(list[0], &month_title(year, month), list.len(), 184);
                card.connect_clicked(glib::clone!(
                    #[weak]
                    obj,
                    move |_| {
                        obj.imp().switcher.set_active_name(Some("all"));
                        obj.imp().scroll_to_month(year, month);
                    }
                ));
                self.months.append(&card);
            }
        }

        /// A card with a cover photo, a title and the number of items
        fn card(&self, cover: &Item, title: &str, count: usize, size: i32) -> gtk::Button {
            let picture = self.picture(&cover.path, size);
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
            let button = gtk::Button::new();
            button.set_child(Some(&overlay));
            button.add_css_class("gallery-card");
            button.update_property(&[gtk::accessible::Property::Label(title)]);
            button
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
        fn fill_rows(&self) {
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

        fn tile(&self, item: &Item, size: i32) -> gtk::Button {
            let obj = self.obj();
            let overlay = gtk::Overlay::new();
            let picture = self.picture(&item.path, size);
            if let Some(sizer) = picture.child() {
                sizer.add_css_class("gallery-tile-picture");
            }
            overlay.set_child(Some(&picture));
            if item.video {
                let badge = gtk::Image::from_icon_name("glance-play-symbolic");
                badge.add_css_class("gallery-badge");
                badge.set_halign(gtk::Align::Start);
                badge.set_valign(gtk::Align::End);
                overlay.add_overlay(&badge);
            }
            let button = gtk::Button::new();
            button.set_child(Some(&overlay));
            button.add_css_class("gallery-tile");
            let name = item
                .path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default();
            button.update_property(&[gtk::accessible::Property::Label(&name)]);
            let path = item.path.clone();
            button.connect_clicked(glib::clone!(
                #[weak]
                obj,
                move |_| {
                    if let Some(open) = obj.imp().open.borrow().as_ref() {
                        open(&path);
                    }
                }
            ));
            button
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

        /// Sidebar entries: library, videos, screenshots and the folders
        pub(super) fn fill_sidebar(&self) {
            let items = self.items.borrow().clone();
            let roots = library::roots();
            let mut sources = vec![Source::Library, Source::Videos];
            let screenshots = glib::user_special_dir(glib::UserDirectory::Pictures)
                .map(|pictures| pictures.join("Screenshots"))
                .filter(|dir| items.iter().any(|item| item.path.starts_with(dir)));
            if let Some(dir) = &screenshots {
                sources.push(Source::Screenshots(dir.clone()));
            }
            // Folders right inside the library folders that have photos
            let mut folders: Vec<PathBuf> = Vec::new();
            for item in items.iter() {
                for root in &roots {
                    if let Ok(rest) = item.path.strip_prefix(root)
                        && rest.components().count() > 1
                        && let Some(first) = rest.components().next()
                    {
                        let folder = root.join(first);
                        if Some(&folder) != screenshots.as_ref() && !folders.contains(&folder) {
                            folders.push(folder);
                        }
                    }
                }
            }
            folders.sort();
            let first_folder = sources.len();
            sources.extend(folders.into_iter().map(Source::Folder));

            let selected = self.source.borrow().clone().unwrap_or(Source::Library);
            self.sidebar.remove_all();
            let mut select = None;
            for (index, source) in sources.iter().enumerate() {
                let (icon, label) = match source {
                    Source::Library => ("glance-library-symbolic", gettext("Library")),
                    Source::Videos => ("glance-video-symbolic", gettext("Videos")),
                    Source::Screenshots(_) => ("glance-screenshots-symbolic", gettext("Screenshots")),
                    Source::Folder(dir) => (
                        "glance-folder-symbolic",
                        dir.file_name()
                            .map(|name| name.to_string_lossy().to_string())
                            .unwrap_or_default(),
                    ),
                };
                let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                row_box.append(&gtk::Image::from_icon_name(icon));
                let text = gtk::Label::new(Some(&label));
                text.set_ellipsize(gtk::pango::EllipsizeMode::End);
                row_box.append(&text);
                let row = gtk::ListBoxRow::new();
                row.set_child(Some(&row_box));
                if index == first_folder {
                    row.set_header(Some(&{
                        let header = gtk::Label::new(Some(&gettext("Folders")));
                        header.add_css_class("heading");
                        header.add_css_class("dimmed");
                        header.set_halign(gtk::Align::Start);
                        header.set_margin_top(12);
                        header.set_margin_start(12);
                        header
                    }));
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
    /// Calls `open` with the path of a clicked photo or video
    pub fn connect_open(&self, open: impl Fn(&Path) + 'static) {
        self.imp().open.replace(Some(Box::new(open)));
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
