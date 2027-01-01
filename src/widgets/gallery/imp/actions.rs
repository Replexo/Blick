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

//! The actions of menus and shortcuts

use super::*;

impl LpGallery {
    pub(super) fn install_actions(&self) {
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
                obj.mark_favorites(&selected, !all);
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

        let comics_sort = gio::SimpleAction::new_stateful(
            "comics-sort",
            Some(glib::VariantTy::STRING),
            &settings().string("comics-sort").to_variant(),
        );
        comics_sort.connect_activate(glib::clone!(
            #[weak]
            obj,
            move |action, target| {
                if let Some(order) = target.and_then(|x| x.get::<String>()) {
                    let _ = settings().set_string("comics-sort", &order);
                    action.set_state(&order.to_variant());
                    obj.imp().fill_comics();
                }
            }
        ));
        actions.add_action(&comics_sort);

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

        let paste = gio::SimpleAction::new("paste-adjustments", None);
        paste.connect_activate(glib::clone!(
            #[weak]
            obj,
            move |_, _| obj.imp().paste_adjustments()
        ));
        actions.add_action(&paste);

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
            Some("all-pdfs-are-books"),
            glib::clone!(
                #[weak]
                obj,
                move |_, _| obj.rescan()
            ),
        );
        // Favourites from before get their stars too
        settings().connect_changed(
            Some("favorites-in-xmp"),
            glib::clone!(
                #[weak]
                obj,
                move |_, _| {
                    let favorites: Vec<PathBuf> = obj.imp().favorites.borrow().iter().cloned().collect();
                    obj.write_stars(&favorites, true);
                    obj.read_stars();
                }
            ),
        );
        settings().connect_changed(
            Some("search-photo-text"),
            glib::clone!(
                #[weak]
                obj,
                move |_, _| obj.read_texts()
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

        let remove_smart = gio::SimpleAction::new("remove-smart-album", Some(glib::VariantTy::STRING));
        remove_smart.connect_activate(glib::clone!(
            #[weak]
            obj,
            move |_, target| {
                let Some(name) = target.and_then(|x| x.get::<String>()) else {
                    return;
                };
                // Once the menu, which goes with its row, has closed
                glib::idle_add_local_once(glib::clone!(
                    #[weak]
                    obj,
                    move || obj.imp().remove_smart_album(&name)
                ));
            }
        ));
        actions.add_action(&remove_smart);

        // Albums on photo servers, by `cloud::Album::key`
        for (name, act) in [
            ("server-album-add", LpGallery::add_to_server_album as fn(&LpGallery, String)),
            ("server-album-new", LpGallery::new_server_album),
            ("server-album-rename", LpGallery::rename_server_album),
            ("server-album-delete", LpGallery::delete_server_album),
        ] {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            action.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, target| {
                    let Some(key) = target.and_then(|x| x.get::<String>()) else {
                        return;
                    };
                    // Once the menu has closed
                    glib::idle_add_local_once(glib::clone!(
                        #[weak]
                        obj,
                        move || act(obj.imp(), key)
                    ));
                }
            ));
            actions.add_action(&action);
        }
        let take_out = gio::SimpleAction::new("server-album-remove", None);
        take_out.connect_activate(glib::clone!(
            #[weak]
            obj,
            move |_, _| obj.imp().remove_from_server_album()
        ));
        actions.add_action(&take_out);

        let slideshow = gio::SimpleAction::new("slideshow", None);
        slideshow.connect_activate(glib::clone!(
            #[weak]
            obj,
            move |_, _| obj.imp().start_slideshow()
        ));
        actions.add_action(&slideshow);

        let save_search = gio::SimpleAction::new("save-search", None);
        save_search.connect_activate(glib::clone!(
            #[weak]
            obj,
            move |_, _| obj.imp().save_search()
        ));
        actions.add_action(&save_search);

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
}
