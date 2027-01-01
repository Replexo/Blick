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

//! Search by name, date, place and the text in photos, and searches kept
//! as smart albums

use super::*;

/// Shorter words are not looked for in the text of photos, where nearly
/// every photo with text would have them
const SHORTEST_TEXT: usize = 3;
/// Longest side photos are read at
const READ_SIZE: i32 = 2000;

/// What is searched: every word has to be in a photo's name, folder, date,
/// place or text
pub(super) struct Query(Vec<String>);

impl Query {
    pub(super) fn new(text: &str) -> Self {
        Self(text.split_whitespace().map(str::to_lowercase).collect())
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether every word is in `about` or, when long enough, in `text`
    #[cfg(test)]
    fn matches_parts(&self, about: &str, text: &str) -> bool {
        self.0.iter().all(|word| {
            about.contains(word.as_str()) || (word.chars().count() >= SHORTEST_TEXT && text.contains(word.as_str()))
        })
    }

    pub(super) fn matches(&self, item: &Item, place: Option<&String>, text: Option<&(i64, String)>) -> bool {
        let text = text.map_or("", |(_, text)| text.as_str());
        let place = place.map(|place| place.to_lowercase());
        SEARCH_KEYS.with_borrow_mut(|keys| {
            // Made once for each photo, not again for every letter typed
            if keys.get(&item.path).is_none_or(|(date, _)| *date != item.date) {
                keys.insert(item.path.clone(), (item.date, search_key(item)));
            }
            let key = keys.get(&item.path).map_or("", |(_, key)| key);
            self.0.iter().all(|word| {
                key.contains(word.as_str())
                    || place.as_deref().is_some_and(|place| place.contains(word.as_str()))
                    || (word.chars().count() >= SHORTEST_TEXT && text.contains(word.as_str()))
            })
        })
    }
}

thread_local! {
    /// What each photo is found by, besides its place and text: its month
    /// and year, file name and folder, in lower case
    static SEARCH_KEYS: std::cell::RefCell<HashMap<PathBuf, (i64, Box<str>)>> = Default::default();
}

fn search_key(item: &Item) -> Box<str> {
    let (year, month) = year_month(item.date);
    let mut about = month_title(year, month);
    // The folder of a cloud photo is only its id on the server
    let parts = if crate::cloud::is_remote(&item.path) { 1 } else { 2 };
    for part in item.path.iter().rev().take(parts) {
        about.push('\n');
        about.push_str(&part.to_string_lossy());
    }
    about.to_lowercase().into_boxed_str()
}

/// The smart albums: a name and what it searches
pub(super) fn smart_albums() -> Vec<(String, String)> {
    settings().value("smart-albums").get().unwrap_or_default()
}

fn save_smart_albums(albums: &[(String, String)]) {
    if let Err(err) = settings().set_value("smart-albums", &albums.to_vec().to_variant()) {
        tracing::warn!("Could not keep the smart albums: {err}");
    }
}

impl imp::LpGallery {
    /// The photos and videos a smart album holds now
    pub(super) fn smart_items(&self, name: &str) -> Vec<Item> {
        let Some((_, query)) = smart_albums().into_iter().find(|(other, _)| other == name) else {
            return Vec::new();
        };
        let query = Query::new(&query);
        let (copies, _) = self.copies();
        let hidden = self.hidden.borrow();
        let places = self.place_names.borrow();
        let texts = self.texts.borrow();
        self.items
            .borrow()
            .iter()
            .filter(|item| {
                library::shelf(&item.path).is_none() && !hidden.contains(&item.path) && !copies.contains_key(&item.path)
            })
            .filter(|item| query.matches(item, places.get(&item.path), texts.get(&item.path)))
            .cloned()
            .collect()
    }

    /// Looks up the towns of the photos that have none yet, then shows the
    /// page again; whether there were any
    pub(super) fn look_up_places(&self) -> bool {
        let missing: Vec<(PathBuf, (f64, f64))> = {
            let known = self.place_names.borrow();
            let items = self.items.borrow();
            let unknown = items.iter().filter(|item| !known.contains_key(&item.path));
            unknown.filter_map(|item| Some((item.path.clone(), item.location?))).collect()
        };
        if missing.is_empty() {
            return false;
        }
        if self.places_asked.replace(true) {
            return true;
        }
        let obj = self.obj();
        glib::spawn_future_local(glib::clone!(
            #[weak]
            obj,
            async move {
                let found = gio::spawn_blocking(move || {
                    missing
                        .into_iter()
                        .map(|(path, location)| {
                            let name = library::place_name(location)
                                .unwrap_or_else(|| format!("{:.1}°, {:.1}°", location.0, location.1));
                            (path, name)
                        })
                        .collect::<Vec<_>>()
                })
                .await
                .unwrap_or_default();
                let imp = obj.imp();
                imp.places_asked.set(false);
                imp.place_names.borrow_mut().extend(found);
                if imp.source.borrow().as_ref() == Some(&Source::Places) {
                    imp.fill_places();
                }
                imp.search_grew();
            }
        ));
        true
    }

    /// Shows the page again when it depends on places and text, of which
    /// more is known now
    fn search_grew(&self) {
        let depends = !self.search.text().is_empty()
            || matches!(self.source.borrow().as_ref(), Some(Source::Smart(_) | Source::Albums));
        // Not while selecting, where photos should stay in their place
        if depends && !self.select_button.is_active() {
            self.refresh();
        }
    }

    /// Asks for a name and keeps the search as a smart album
    pub(super) fn save_search(&self) {
        let obj = self.obj();
        let query = self.search.text().trim().to_owned();
        if query.is_empty() {
            return;
        }
        let taken: Vec<String> = smart_albums().into_iter().map(|(name, _)| name).collect();
        let entry = gtk::Entry::new();
        entry.set_placeholder_text(Some(&gettext("Album Name")));
        entry.set_activates_default(true);
        let dialog = adw::AlertDialog::new(
            Some(&gettext("New Smart Album")),
            Some(&gettext_f("Shows every photo and video found for “{}”, also new ones.", [query.clone()])),
        );
        dialog.add_response("cancel", &gettext("_Cancel"));
        dialog.add_response("create", &gettext("C_reate"));
        dialog.set_response_appearance("create", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("create"));
        dialog.set_close_response("cancel");
        dialog.set_extra_child(Some(&entry));
        entry.connect_changed(glib::clone!(
            #[weak]
            dialog,
            move |entry| {
                let name = entry.text();
                let name = name.trim();
                dialog.set_response_enabled("create", !name.is_empty() && !taken.iter().any(|other| other == name));
            }
        ));
        dialog.set_response_enabled("create", false);
        entry.set_text(&query);
        dialog.connect_response(
            Some("create"),
            glib::clone!(
                #[weak]
                obj,
                #[weak]
                entry,
                move |_, _| {
                    let imp = obj.imp();
                    let name = entry.text().trim().to_owned();
                    let mut albums = smart_albums();
                    albums.push((name.clone(), query.clone()));
                    save_smart_albums(&albums);
                    imp.search_button.set_active(false);
                    imp.search.set_text("");
                    imp.fill_sidebar();
                    imp.show_source(Source::Smart(name));
                    imp.fill_sidebar();
                }
            ),
        );
        dialog.present(Some(&*obj));
        // Typing goes into the name, not to the search behind
        entry.grab_focus();
    }

    /// Takes a smart album away; its photos stay
    pub(super) fn remove_smart_album(&self, name: &str) {
        let mut albums = smart_albums();
        albums.retain(|(other, _)| other != name);
        save_smart_albums(&albums);
        if self.source.borrow().as_ref() == Some(&Source::Smart(name.to_owned())) {
            self.show_source(Source::Library);
        }
        self.fill_sidebar();
        self.refresh();
    }
}

impl LpGallery {
    /// Reads the text in photos not read yet, one at a time, while the
    /// computer is plugged in and nothing else is loading
    pub(super) fn read_texts(&self) {
        if !settings().boolean("search-photo-text") {
            self.imp().texts.take();
            crate::photo_text::clear();
            return;
        }
        let generation = self.imp().warm_generation.get();
        let weak = self.downgrade();
        glib::spawn_future_local(async move {
            let current = || {
                weak.upgrade().filter(|obj| {
                    obj.imp().warm_generation.get() == generation && settings().boolean("search-photo-text")
                })
            };
            let saved = gio::spawn_blocking(crate::photo_text::load).await.unwrap_or_default();
            let wanted: Vec<(PathBuf, i64)> = {
                let Some(obj) = current() else { return };
                let imp = obj.imp();
                let items = imp.items.borrow().clone();
                let hidden = imp.hidden.borrow();
                let photos: HashMap<&Path, i64> = items
                    .iter()
                    .filter(|item| {
                        !item.video
                            && library::shelf(&item.path).is_none()
                            && !crate::cloud::is_remote(&item.path)
                            && !hidden.contains(&item.path)
                    })
                    .map(|item| (item.path.as_path(), item.modified))
                    .collect();
                let mut texts = imp.texts.borrow_mut();
                for (path, text) in saved {
                    texts.entry(path).or_insert(text);
                }
                // Photos that are gone, hidden or changed are forgotten
                let before = texts.len();
                texts.retain(|path, (modified, _)| photos.get(path.as_path()) == Some(modified));
                if texts.len() != before {
                    crate::photo_text::save(&texts);
                }
                // The newest first, as the library is sorted
                items
                    .iter()
                    .filter(|item| photos.contains_key(item.path.as_path()) && !texts.contains_key(&item.path))
                    .map(|item| (item.path.clone(), item.modified))
                    .collect()
            };
            if let Some(obj) = current() {
                obj.imp().search_grew();
            }
            tracing::debug!("{} photos to read text in", wanted.len());
            let mut found = 0;
            for (path, modified) in wanted {
                loop {
                    if current().is_none() {
                        return;
                    }
                    if on_battery() {
                        glib::timeout_future_seconds(60).await;
                    } else if !Thumbnails::shared().idle() {
                        glib::timeout_future_seconds(1).await;
                    } else {
                        break;
                    }
                }
                let start = std::time::Instant::now();
                let texture = match quick_thumbnail(path.clone(), READ_SIZE).await {
                    Some(texture) => Some(texture),
                    None => glycin_thumbnail(gio::File::for_path(&path), READ_SIZE).await,
                };
                let text = match texture {
                    Some(texture) => match crate::ocr::read_text(texture).await {
                        Ok(text) => crate::photo_text::clean(&text),
                        // No language data: nothing can be read
                        Err(err) => {
                            tracing::debug!("Not reading the text in photos: {err}");
                            return;
                        }
                    },
                    None => String::new(),
                };
                let Some(obj) = current() else { return };
                crate::photo_text::add(&path, modified, &text);
                found += usize::from(!text.is_empty());
                obj.imp().texts.borrow_mut().insert(path, (modified, text));
                if found == 25 {
                    found = 0;
                    obj.imp().search_grew();
                }
                drop(obj);
                // Rests as long as it worked, so the computer stays cool
                glib::timeout_future(start.elapsed().max(std::time::Duration::from_millis(50))).await;
            }
            if found > 0
                && let Some(obj) = current()
            {
                obj.imp().search_grew();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_is_found() {
        let about = "june 2025\nimg_1.jpg\ntrip\nberlin, germany";
        let text = "total due 12.50";
        let matches = |query: &str| Query::new(query).matches_parts(about, text);
        assert!(matches("Berlin 2025"));
        assert!(matches("june berlin total"));
        assert!(!matches("berlin 2024"));
        // Too short to look for in the text
        assert!(!matches("du"));
        assert!(matches("due"));
        assert!(Query::new("  ").is_empty());
    }
}
