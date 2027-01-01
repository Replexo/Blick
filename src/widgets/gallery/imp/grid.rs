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

//! The timeline of photos

use super::*;

impl LpGallery {
    /// Month titles and rows of tiles for the all-photos list
    pub(in crate::widgets::gallery) fn fill_rows(&self) {
        let columns = self.columns.get().max(1);
        let mut new_rows = Vec::new();
        if self.source.borrow().as_ref() == Some(&Source::Duplicates) {
            // One group of copies after another
            let query = Query::new(&self.search.text());
            let places = self.place_names.borrow();
            let texts = self.texts.borrow();
            for group in self.duplicates.borrow().iter() {
                let group: Vec<Item> = group
                    .iter()
                    .filter(|item| {
                        query.is_empty() || query.matches(item, places.get(&item.path), texts.get(&item.path))
                    })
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
    pub(super) fn justify_width(&self) -> Option<i32> {
        if !settings().boolean("library-whole-photos") {
            return None;
        }
        let width = self.list.borrow().as_ref()?.width();
        // Row margins and the list's own row padding, as for squares
        (width > 0).then_some(width - 24 - 12)
    }

    /// Rows of `items`: squares in `columns`, or justified whole photos
    pub(super) fn push_tiles(&self, rows: &mut Vec<Row>, items: &[Item], columns: usize) {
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

    pub(super) fn fill_row(&self, container: &gtk::Box, row: &Row) {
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

    pub(super) fn tile(&self, item: &Item, width: i32, height: i32) -> gtk::Overlay {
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
    pub(super) fn set_timeline(&self, rows: Vec<Row>) {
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
    pub(super) fn row_heights(&self, rows: &[Row]) -> Vec<i32> {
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
    pub(super) fn update_months(&self) {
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

    pub(super) fn update_scrubber_view(&self) {
        if let Some(adjustment) = self.list.borrow().as_ref().and_then(|list| list.vadjustment()) {
            self.scrubber.set_view(adjustment.value(), adjustment.page_size());
        }
    }

    pub(super) fn scroll_to_row(&self, matches: impl Fn(&Row) -> bool) {
        let Some(list) = self.list.borrow().clone() else {
            return;
        };
        let index = self.rows.borrow().iter().position(matches);
        if let Some(index) = index {
            list.scroll_to_row(index);
        }
    }

    pub(super) fn scroll_to_year(&self, year: i32) {
        self.scroll_to_row(|row| matches!(row, Row::Month { year: y, .. } if *y == year));
    }

    pub(super) fn scroll_to_month(&self, year: i32, month: u32) {
        let title = month_title(year, month);
        self.scroll_to_row(|row| matches!(row, Row::Month { title: t, .. } if *t == title));
    }
}
