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

//! Albums

use super::*;

impl LpGallery {
    /// Albums to move the selection to, and a new one
    pub(super) fn move_menu(&self) -> gio::Menu {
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
        // Those on a photo server, and out of the one shown
        let known = crate::cloud::albums();
        for account in crate::cloud::album_accounts() {
            let section = gio::Menu::new();
            let entry = |label: &str, action: &str, key: &str| {
                section.append(Some(label), Some(&gio::Action::print_detailed_name(action, Some(&key.to_variant()))));
            };
            for album in known.iter().filter(|album| album.account == account) {
                entry(&album.name.replace('_', "__"), "gallery.server-album-add", &album.key());
            }
            entry(&gettext("New Album…"), "gallery.server-album-new", &account.id);
            if let Some(Source::ServerAlbum(key)) = self.source.borrow().as_ref()
                && key.starts_with(&account.id)
            {
                section.append(Some(&gettext("Remove From This Album")), Some("gallery.server-album-remove"));
            }
            menu.append_section(Some(&account.label()), &section);
        }
        menu
    }

    /// Asks for a name and makes the album's folder; selected items go
    /// into it
    pub(super) fn new_album(&self) {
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
        // Typing goes into the name, not to the search behind
        entry.grab_focus();
    }

    /// Album cards, which open the album and are dragged to pin it
    pub(super) fn fill_albums(&self) {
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
                            && library::shelf(&item.path).is_none()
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
        // With a search, the albums with it in their name
        let query = self.search.text().trim().to_lowercase();
        let found = |name: &str| name.to_lowercase().contains(&query);
        // Searches kept as albums come first
        for (name, _) in smart_albums().into_iter().filter(|(name, _)| found(name)) {
            let inside = self.smart_items(&name);
            let card = self.cover_card(inside.first(), &name, &count_text(&inside), 184);
            let menu = gio::Menu::new();
            menu.append(
                Some(&gettext("_Remove Smart Album")),
                Some(&gio::Action::print_detailed_name("gallery.remove-smart-album", Some(&name.to_variant()))),
            );
            on_click(&card, glib::clone!(
                #[weak]
                obj,
                move || obj.imp().show_source_from(Source::Smart(name.clone()), Source::Albums)
            ));
            add_card_menu(&card, &menu);
            self.albums.append(&card);
        }
        // The ones on photo servers, with the server's name
        let (copies, _) = self.copies();
        let by_folder: HashMap<&Path, &Item> = items
            .iter()
            .filter(|item| crate::cloud::is_remote(&item.path))
            .filter_map(|item| Some((item.path.parent()?, item)))
            .collect();
        for album in crate::cloud::albums().into_iter().filter(|album| found(&album.name)) {
            let mut inside: Vec<&Item> =
                album.photos.iter().filter_map(|dir| by_folder.get(dir.as_path()).copied()).collect();
            inside.sort_by_key(|item| std::cmp::Reverse(item.date));
            // The picture here loads faster than its copy there
            let cover = inside.first().map(|item| {
                let mut item = (*item).clone();
                if let Some(original) = copies.get(&item.path) {
                    item.path = original.clone();
                }
                item
            });
            let caption = format!("{} · {}", album.account.service.name(), count_text(inside.iter().copied()));
            let card = self.cover_card(cover.as_ref(), &album.name, &caption, 184);
            let key = album.key();
            let menu = gio::Menu::new();
            for (label, action) in [
                (gettext("_Rename…"), "gallery.server-album-rename"),
                (gettext("_Delete Album"), "gallery.server-album-delete"),
            ] {
                menu.append(Some(&label), Some(&gio::Action::print_detailed_name(action, Some(&key.to_variant()))));
            }
            on_click(&card, glib::clone!(
                #[weak]
                obj,
                move || obj.imp().show_source_from(Source::ServerAlbum(key.clone()), Source::Albums)
            ));
            add_card_menu(&card, &menu);
            self.albums.append(&card);
        }
        for (album, inside) in albums.into_iter().filter(|(album, _)| found(&file_name(album))) {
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
            add_card_menu(&card, &menu);
            card.set_tooltip_text(Some(&gettext("Drag to the sidebar to pin it")));
            self.albums.append(&card);
        }
    }

    /// Asks for the name of an album on a server, then calls `done` with it
    fn ask_album_name(&self, title: &str, button: &str, name: &str, done: impl Fn(&Self, String) + 'static) {
        let entry = gtk::Entry::new();
        entry.set_text(name);
        entry.set_placeholder_text(Some(&gettext("Album Name")));
        entry.set_activates_default(true);
        let dialog = adw::AlertDialog::new(Some(title), None);
        dialog.add_response("cancel", &gettext("_Cancel"));
        dialog.add_response("done", button);
        dialog.set_response_appearance("done", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("done"));
        dialog.set_close_response("cancel");
        dialog.set_extra_child(Some(&entry));
        dialog.connect_response(
            Some("done"),
            glib::clone!(
                #[weak(rename_to = imp)]
                self,
                #[weak]
                entry,
                move |_, _| {
                    let name = entry.text().trim().to_string();
                    if !name.is_empty() {
                        done(&imp, name);
                    }
                }
            ),
        );
        dialog.present(Some(&*self.obj()));
        // Typing goes into the name, not to the search behind
        entry.grab_focus();
    }

    /// Runs `work` on a server album, then shows how it is now, or why not
    fn change_server_album(&self, done: String, work: impl Future<Output = Result<(), String>> + 'static) {
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = imp)]
            self,
            async move {
                match work.await {
                    Ok(()) => {
                        if !done.is_empty() {
                            imp.toast(&done);
                        }
                        imp.refresh();
                    }
                    Err(err) => imp.toast(&gettext("Could not change the album: {}").replacen("{}", &err, 1)),
                }
            }
        ));
    }

    pub(super) fn add_to_server_album(&self, key: String) {
        let paths: Vec<PathBuf> = self.selection.borrow().iter().cloned().collect();
        let Some(album) = crate::cloud::albums().into_iter().find(|album| album.key() == key) else {
            return;
        };
        if paths.is_empty() {
            return;
        }
        self.leave_selection();
        self.toast(&gettext_f("Adding to {}…", [&album.name]));
        self.change_server_album(gettext_f("Added to {}", [&album.name]), async move {
            crate::cloud::add_to_album(&album.account, &album.id, &paths).await.map(|_| ())
        });
    }

    pub(super) fn new_server_album(&self, account: String) {
        let Some(account) = crate::cloud::album_accounts().into_iter().find(|other| other.id == account) else {
            return;
        };
        self.ask_album_name(&gettext("New Album"), &gettext("C_reate"), "", move |imp, name| {
            let paths: Vec<PathBuf> = imp.selection.borrow().iter().cloned().collect();
            let account = account.clone();
            imp.leave_selection();
            imp.change_server_album(gettext_f("Created {}", [&name]), async move {
                crate::cloud::create_album(&account, &name, &paths).await
            });
        });
    }

    pub(super) fn remove_from_server_album(&self) {
        let paths: Vec<PathBuf> = self.selection.borrow().iter().cloned().collect();
        let Some(Source::ServerAlbum(key)) = self.source.borrow().clone() else {
            return;
        };
        let Some(album) = crate::cloud::albums().into_iter().find(|album| album.key() == key) else {
            return;
        };
        self.leave_selection();
        self.change_server_album(String::new(), async move { crate::cloud::remove_from_album(&album, &paths).await });
    }

    pub(super) fn rename_server_album(&self, key: String) {
        let Some(album) = crate::cloud::albums().into_iter().find(|album| album.key() == key) else {
            return;
        };
        let name = album.name.clone();
        self.ask_album_name(&gettext("Rename Album"), &gettext("_Rename"), &name, move |imp, name| {
            let album = album.clone();
            imp.change_server_album(String::new(), async move { crate::cloud::rename_album(&album, &name).await });
        });
    }

    pub(super) fn delete_server_album(&self, key: String) {
        let Some(album) = crate::cloud::albums().into_iter().find(|album| album.key() == key) else {
            return;
        };
        let dialog = adw::AlertDialog::new(
            Some(&gettext_f("Delete {}?", [&album.name])),
            Some(&gettext_f("The album is deleted on {}. Its photos stay there.", [album.account.service.name()])),
        );
        dialog.add_response("cancel", &gettext("_Cancel"));
        dialog.add_response("delete", &gettext("_Delete"));
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");
        dialog.connect_response(
            Some("delete"),
            glib::clone!(
                #[weak(rename_to = imp)]
                self,
                move |_, _| {
                    let album = album.clone();
                    imp.change_server_album(String::new(), async move { crate::cloud::delete_album(&album).await });
                }
            ),
        );
        dialog.present(Some(&*self.obj()));
    }

    pub(super) fn rename_album(&self, album: PathBuf) {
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
        // Typing goes into the name, not to the search behind
        entry.grab_focus();
    }

    /// Asks, then moves the album and everything in it to the trash
    pub(super) fn delete_album(&self, album: PathBuf) {
        let obj = self.obj();
        let dialog = adw::AlertDialog::new(
            Some(&gettext("Delete Album?")),
            Some(&gettext("The album's folder and everything in it go to the trash.")),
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
    pub(super) fn pin(&self, path: &str, pinned: bool) {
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
}

/// Opens `menu` with a right click on `card`
fn add_card_menu(card: &gtk::Overlay, menu: &gio::Menu) {
    let popover = gtk::PopoverMenu::from_model(Some(menu));
    popover.set_parent(card);
    popover.set_has_arrow(false);
    // Goes with the card, when the page is filled again
    card.connect_destroy(glib::clone!(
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
    card.add_controller(click);
}
