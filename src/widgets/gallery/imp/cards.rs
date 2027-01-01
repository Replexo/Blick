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

//! Years, months, days and film posters as cards

use super::*;

impl LpGallery {
    /// Year and month cards
    pub(super) fn fill_cards(&self) {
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
    pub(super) fn card(&self, cover: Option<&Item>, title: &str, caption: &str, size: i32) -> gtk::Overlay {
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
    pub(super) fn cover_card(&self, cover: Option<&Item>, title: &str, caption: &str, size: i32) -> gtk::Overlay {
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
    pub(super) fn picture(&self, path: &Path, size: i32) -> gtk::Overlay {
        self.picture_fit(path, size, size, gtk::ContentFit::Cover)
    }

    /// As `picture`, `width` by `height`, the photo fitted as `fit` says
    pub(super) fn picture_fit(&self, path: &Path, width: i32, height: i32, fit: gtk::ContentFit) -> gtk::Overlay {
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
        // Pixels the tile shows on its longest side
        let want = size * self.obj().scale_factor();
        // Already in memory: shown at once, so a rebuilt row does not flash
        let in_memory = thumbnails.in_memory(&path, want);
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
                let asked = std::time::Instant::now();
                match thumbnails.fetch(&path, alive, want).await {
                    // Scrolled away before its turn: wait again
                    Fetch::Skipped => continue 'wait,
                    Fetch::Done(texture) => {
                        if let Some(texture) = texture
                            && let Some(picture) = weak.upgrade()
                            && *picture.widget_name() == *path.to_string_lossy()
                        {
                            picture.set_paintable(Some(&texture));
                            // Fades in when it took long enough to be seen
                            // missing; quick ones show at once, which keeps
                            // fast scrolling from animating hundreds
                            if asked.elapsed() > std::time::Duration::from_millis(120) {
                                fade_in(&picture, 150);
                            }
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
    pub(super) fn wake_with(&self, scroll: &gtk::ScrolledWindow) {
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
    pub(in crate::widgets::gallery) fn wake_scroll_waiters(&self) {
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

    /// Posters of the films, or of the shows with their episodes
    pub(super) fn fill_posters(&self) {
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
            let label = cover_name(&title);
            let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
            card.append(&frame);
            card.append(&label);
            card.add_css_class("gallery-card");
            card.set_halign(gtk::Align::Start);
            card.set_valign(gtk::Align::Start);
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
}

/// The name under a poster, book or audiobook: two lines at most, as wide
/// as the cover
pub(super) fn cover_name(title: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(title));
    label.set_xalign(0.);
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label.set_lines(2);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(1);
    label.set_hexpand(true);
    label.set_tooltip_text(Some(title));
    label.add_css_class("gallery-cover-title");
    label
}

/// Beside the cover at the top of a show, a series or a book last read: its
/// name, a quiet line under it and what else there is
pub(super) fn detail_text(name: &str, rest: &[&gtk::Widget]) -> gtk::Box {
    let heading = gtk::Label::new(Some(name));
    heading.add_css_class("title-1");
    heading.set_xalign(0.);
    heading.set_wrap(true);
    heading.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    let text = gtk::Box::new(gtk::Orientation::Vertical, 6);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);
    text.append(&heading);
    for widget in rest {
        text.append(*widget);
    }
    text
}

/// A quiet line, hidden while empty
pub(super) fn detail_line(line: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(line));
    label.add_css_class("dimmed");
    label.set_xalign(0.);
    label.set_wrap(true);
    label.set_visible(!line.is_empty());
    label
}
