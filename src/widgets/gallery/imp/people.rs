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

//! People, from the cloud accounts

use super::*;

impl LpGallery {
    /// Asks the photo servers for the search's words, after a pause in
    /// typing; their photos join the ones found here
    pub(super) fn ask_servers(&self) {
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

    pub(super) fn person_name(&self, key: &str) -> String {
        self.people
            .borrow()
            .iter()
            .find(|person| person.key() == key)
            .map_or_else(|| gettext("People"), |person| person.name.clone())
    }

    /// A face and name for each person the servers know; asked once a run
    pub(super) fn fill_people(&self) {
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
    pub(super) fn open_person(&self, person: crate::cloud::Person) {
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
}
