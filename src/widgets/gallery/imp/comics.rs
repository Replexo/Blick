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

//! Comics

use super::cards::{cover_name, detail_line, detail_text};
use super::*;

impl LpGallery {
    /// All comics in the library, by series
    pub(super) fn all_series(&self) -> Vec<crate::comic::Series> {
        let items = self.items.borrow().clone();
        let books = items.iter().filter(|item| crate::comic::is_comic(&item.path)).map(|item| item.path.clone()).collect();
        // Servers say which series their books are in
        let (mut all, others) = crate::cloud::series(books);
        all.extend(crate::comic::group(others));
        all
    }

    /// The series with the id `id`
    pub(super) fn series(&self, id: &Path) -> Option<crate::comic::Series> {
        self.all_series().into_iter().find(|series| series.id == id)
    }

    /// A book's cover, `width` wide and half again as tall, with the
    /// number of books not yet read in its corner. Loaded once it comes
    /// on screen, as there may be thousands.
    pub(super) fn comic_cover(&self, cover: &Path, width: i32, unread: usize) -> gtk::Overlay {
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
    pub(super) fn comic_card(&self, cover: &Path, title: &str, unread: usize) -> gtk::Box {
        Self::cover_with_name(&self.comic_cover(cover, COMIC_WIDTH, unread), title)
    }

    /// The square cover of an audiobook with its name under it; headphones
    /// when it has no cover
    fn audiobook_card(&self, track: &Path, title: &str) -> gtk::Box {
        let frame = self.picture_fit(track, COMIC_WIDTH, COMIC_WIDTH, gtk::ContentFit::Cover);
        frame.add_css_class("comic-cover");
        frame.set_halign(gtk::Align::Start);
        frame.set_valign(gtk::Align::Start);
        if let Some(under) = frame.child().and_downcast::<gtk::Box>() {
            let icon = gtk::Image::from_icon_name("glance-headphones-symbolic");
            icon.set_pixel_size(48);
            icon.add_css_class("dimmed");
            icon.set_hexpand(true);
            under.append(&icon);
        }
        Self::cover_with_name(&frame, title)
    }

    fn cover_with_name(frame: &gtk::Overlay, title: &str) -> gtk::Box {
        let label = cover_name(title);
        let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
        card.set_size_request(COMIC_WIDTH, -1);
        card.append(frame);
        card.append(&label);
        card.add_css_class("gallery-card");
        card.set_halign(gtk::Align::Start);
        card.set_valign(gtk::Align::Start);
        card.set_focusable(true);
        card.set_accessible_role(gtk::AccessibleRole::Button);
        card.update_property(&[gtk::accessible::Property::Label(title)]);
        card
    }

    /// Genres as small rounded tags
    pub(super) fn fill_tags(tags: &adw::WrapBox, genres: &[String]) {
        tags.set_child_spacing(6);
        tags.set_line_spacing(6);
        for genre in genres.iter().take(5) {
            let tag = gtk::Label::new(Some(genre));
            tag.add_css_class("comic-tag");
            tags.append(&tag);
        }
        tags.set_visible(!genres.is_empty());
    }

    /// The summary of a book, wrapped
    pub(super) fn comic_summary(text: &str) -> gtk::Label {
        let label = gtk::Label::new(Some(text));
        label.set_wrap(true);
        label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        label.set_xalign(0.);
        label.set_visible(!text.is_empty());
        label.add_css_class("comic-summary");
        label
    }

    /// A book last read, large: cover, name, writer, genres and summary, as
    /// a series' own page
    pub(super) fn comic_hero(&self, book: &Path, series: &crate::comic::Series, progress: crate::comic::Progress) -> gtk::Box {
        let cover = self.comic_cover(book, COMIC_WIDTH, 0);
        let writer = detail_line("");
        let tags = adw::WrapBox::new();
        tags.set_visible(false);
        let summary = Self::comic_summary("");
        summary.set_lines(3);
        summary.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let button = gtk::Button::with_label(&gettext("Continue"));
        button.add_css_class("suggested-action");
        button.add_css_class("pill");
        // E-books have no pages, but a part read
        let title = crate::comic::title(book);
        let place = if crate::book::is_epub(book) {
            match progress.page / 10 {
                0 => String::new(),
                part => gettext_f("{} % read", [part.to_string()]),
            }
        } else {
            let page = gettext_f("Page {} of {}", [(progress.page + 1).to_string(), progress.pages.to_string()]);
            if title == series.name { page } else { format!("{title} · {page}") }
        };
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        buttons.set_margin_top(6);
        buttons.append(&button);
        let place = detail_line(&place);
        // As wide as there is room, before it wraps
        place.set_hexpand(true);
        buttons.append(&place);
        let obj = self.obj();
        let path = book.to_path_buf();
        let name = series.name.clone();
        let series_name = name.clone();
        let series = series.clone();
        button.connect_clicked(glib::clone!(
            #[weak]
            obj,
            move |_| obj.imp().open_comic(&path, &series.name, series.books.clone())
        ));
        let text = detail_text(
            &series_name,
            &[writer.upcast_ref(), tags.upcast_ref(), summary.upcast_ref(), buttons.upcast_ref()],
        );
        let hero = gtk::Box::new(gtk::Orientation::Horizontal, 18);
        hero.append(&cover);
        hero.append(&text);
        hero.set_hexpand(true);
        // The summary and genres come from inside the book
        let source = book.to_path_buf();
        self.fill_detail(source, name, &writer, &tags, &summary);
        hero
    }

    /// Writer, summary and genres come from inside the book, once read
    fn fill_detail(&self, book: PathBuf, series: String, writer: &gtk::Label, tags: &adw::WrapBox, summary: &gtk::Label) {
        glib::spawn_future_local(glib::clone!(
            #[weak]
            writer,
            #[weak]
            tags,
            #[weak]
            summary,
            async move {
                let info = comic_info(book, &series).await;
                for (label, text) in [(&writer, info.writer), (&summary, info.summary)] {
                    label.set_label(text.as_deref().unwrap_or_default());
                    label.set_visible(text.is_some());
                }
                Self::fill_tags(&tags, &info.genres);
            }
        ));
    }

    /// Comics: the books last read, then a cover for each series and
    /// each book on its own, sorted as chosen
    pub(super) fn fill_comics(&self) {
        let books = self.source.borrow().as_ref() == Some(&Source::Books);
        self.comics_library.remove_all();
        while self.comics_hero.n_pages() > 0 {
            self.comics_hero.remove(&self.comics_hero.nth_page(0));
        }
        let progress = crate::comic::progress();
        // With a search, the series with a book that matches
        let shown: HashSet<PathBuf> = self.shown().iter().map(|item| item.path.clone()).collect();
        let mut all = if books {
            crate::book::shelve(self.items.borrow().iter().map(|item| &item.path).filter(|path| {
                library::shelf(path) == Some(library::Shelf::Books)
            }).cloned())
        } else {
            self.all_series()
        };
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
        let hero = !begun.is_empty() && self.search.text().is_empty();
        self.comics_hero_box.set_visible(hero);
        self.comics_title.set_visible(hero);
        self.comics_title.set_label(&if books { gettext("All Books") } else { gettext("All Comics") });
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

    /// Audiobooks: a cover for each, with how much is left of those begun
    pub(super) fn fill_audiobooks(&self) {
        self.comics_library.remove_all();
        self.comics_hero_box.set_visible(false);
        self.comics_title.set_visible(false);
        let places = crate::audiobook::places();
        let mut books = crate::audiobook::group(&self.shown());
        // The ones being listened to first
        books.sort_by_key(|book| {
            std::cmp::Reverse(places.get(&book.id).filter(|place| !place.finished).map_or(0, |place| place.at))
        });
        let obj = self.obj();
        for book in books {
            let card = self.audiobook_card(&book.tracks[0], &book.title);
            let length = f64::from(book.length());
            let place = places.get(&book.id);
            let state = match place {
                Some(place) if place.finished => gettext("Finished"),
                Some(place) if place.track > 0 || place.seconds > 30. => {
                    gettext_f("{} left", [hours(length - book.elapsed(place.track, place.seconds))])
                }
                _ => hours(length),
            };
            let label = gtk::Label::new(Some(&state));
            label.set_xalign(0.);
            label.add_css_class("dimmed");
            label.add_css_class("caption");
            card.append(&label);
            on_click(&card, glib::clone!(
                #[weak]
                obj,
                move || obj.imp().open_audiobook(Some(book.clone()))
            ));
            self.comics_library.append(&card);
        }
        self.wake_scroll_waiters();
    }

    pub(super) fn open_audiobook(&self, book: Option<crate::audiobook::Audiobook>) {
        let Some(book) = book else {
            return;
        };
        self.hide_sidebar_for_media();
        self.pages.set_visible_child_name("audiobook");
        self.audiobook_player.open(book);
    }

    /// A series: its cover with the name, writer, genres, summary and read
    /// buttons beside it, and the books under them, as a show's page
    pub(super) fn fill_comic_series(&self) {
        while let Some(child) = self.comic_header.first_child() {
            self.comic_header.remove(&child);
        }
        self.comic_books.remove_all();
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
        let cover = self.comic_cover(&books[0], COMIC_WIDTH, 0);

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
        read_button.add_css_class("pill");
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
        more.add_css_class("circular");
        more.set_valign(gtk::Align::Center);
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        buttons.set_margin_top(6);
        buttons.append(&read_button);
        buttons.append(&more);
        let writer = detail_line("");
        let tags = adw::WrapBox::new();
        tags.set_visible(false);
        let summary = Self::comic_summary("");
        summary.set_selectable(true);
        let text = detail_text(
            &name,
            &[writer.upcast_ref(), tags.upcast_ref(), summary.upcast_ref(), buttons.upcast_ref()],
        );
        self.comic_header.append(&cover);
        self.comic_header.append(&text);
        self.comic_books_title.set_label(&ngettext("{} Book", "{} Books", books.len() as u32));
        self.fill_detail(books[0].clone(), name.clone(), &writer, &tags, &summary);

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
    pub(super) fn open_comic(&self, path: &Path, name: &str, books: Vec<PathBuf>) {
        // One on a server is downloaded first
        if crate::cloud::is_missing(path) {
            self.toast(&gettext("Downloading…"));
            let (path, name) = (path.to_path_buf(), name.to_string());
            let source = self.source.borrow().clone();
            glib::spawn_future_local(glib::clone!(
                #[weak(rename_to = imp)]
                self,
                async move {
                    match crate::cloud::fetch(&path).await {
                        // Unless another page was opened meanwhile
                        Ok(()) if *imp.source.borrow() == source => imp.open_comic(&path, &name, books),
                        Ok(()) => {}
                        Err(err) => imp.toast(&gettext("Could not download: {}").replacen("{}", &err, 1)),
                    }
                }
            ));
            return;
        }
        self.hide_sidebar_for_media();
        if crate::book::is_epub(path) {
            self.book_reader.open(path);
            self.pages.set_visible_child_name("book");
            self.book_reader.grab_focus();
            return;
        }
        self.reader.open(path, name, books);
        self.pages.set_visible_child_name("reader");
        // Only once it shows, or the keys go on to the grid
        self.reader.grab_focus();
    }
}

/// What `book` says about itself; what it lacks comes from AniList, when
/// the user turned that on
async fn comic_info(book: PathBuf, series: &str) -> crate::comic::Info {
    let mut info = gio::spawn_blocking(move || crate::book::info(&book)).await.unwrap_or_default();
    if info.summary.is_some() && !info.genres.is_empty() {
        return info;
    }
    for name in crate::comic::lookup_names(series) {
        if let Some(found) = crate::media_info::comic(&name).await {
            info.writer = info.writer.or(found.writer);
            info.summary = info.summary.or(found.summary);
            if info.genres.is_empty() {
                info.genres = found.genres;
            }
            break;
        }
    }
    info
}

/// `seconds` as "3 h 20 min"
fn hours(seconds: f64) -> String {
    let minutes = (seconds.max(0.) / 60.).round() as u32;
    if minutes < 60 {
        gettext_f("{} min", [minutes.to_string()])
    } else {
        gettext_f("{} h {} min", [(minutes / 60).to_string(), (minutes % 60).to_string()])
    }
}
