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

//! Selecting photos, and what is done with them

use super::*;

impl LpGallery {
    pub(in crate::widgets::gallery) fn enter_selection(&self) {
        self.select_button.set_active(true);
        self.obj().add_css_class("selecting");
        self.selection_bar.set_reveal_child(true);
        self.upload_button.set_visible(!crate::cloud::upload_accounts().is_empty());
        self.paste_button.set_visible(crate::editing::adjust::copied().is_some());
        self.update_selection_title();
        self.show_view();
    }

    pub(in crate::widgets::gallery) fn leave_selection(&self) {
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

    pub(super) fn set_selected(&self, path: &Path, tile: &gtk::Widget, selected: bool) {
        if selected {
            self.selection.borrow_mut().insert(path.to_path_buf());
            tile.add_css_class("selected");
        } else {
            self.selection.borrow_mut().remove(path);
            tile.remove_css_class("selected");
        }
        self.update_selection_title();
    }

    /// Selects all copies but the best of each group of duplicates,
    /// as Apple Photos' Merge keeps the best one; the Trash button then
    /// moves them to Recently Deleted, where they can be restored
    pub(in crate::widgets::gallery) fn select_extra_copies(&self) {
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
    pub(in crate::widgets::gallery) fn select_all(&self) {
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

    pub(super) fn update_selection_title(&self) {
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
                "paste-adjustments",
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
    pub(super) fn drag_select_at(&self, list: &gtk::Widget, event: &gdk::Event) {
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
    pub(super) fn selected_here(&self) -> Vec<PathBuf> {
        let selected = self.selection.borrow().clone();
        let here: Vec<PathBuf> = selected.iter().filter(|path| !crate::cloud::is_remote(path)).cloned().collect();
        if here.is_empty() && !selected.is_empty() {
            self.toast(&gettext("Cloud photos are changed and deleted on their server"));
        }
        here
    }

    /// `paths` once all are on this computer: cloud photos are downloaded
    /// first, and those that could not be are left out
    pub(super) async fn downloaded(&self, paths: Vec<PathBuf>) -> Vec<PathBuf> {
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
    pub(super) fn copy_selection(&self) {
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

    /// Moves the selection to the trash; with photos on a server that has
    /// one, or copies of these there, asks about those first
    pub(super) fn trash_selection(&self) {
        let selected = self.selection.borrow().clone();
        let there: Vec<PathBuf> = selected.iter().filter(|path| crate::cloud::can_trash(path)).cloned().collect();
        let (_, originals) = self.copies();
        let copies: Vec<PathBuf> =
            selected.iter().filter_map(|path| originals.get(path)).filter(|path| crate::cloud::can_trash(path)).cloned().collect();
        if there.is_empty() && copies.is_empty() {
            self.trash_here();
            return;
        }
        let here = selected.iter().any(|path| !crate::cloud::is_remote(path));
        let count = there.len() + copies.len();
        let dialog = adw::AlertDialog::new(
            Some(&if here { gettext("Also Delete on the Server?") } else { gettext("Delete on the Server?") }),
            Some(&ngettext(
                "{} photo goes to the server's own trash, where it can be restored for a while.",
                "{} photos go to the server's own trash, where they can be restored for a while.",
                count as u32,
            )),
        );
        dialog.add_response("cancel", &gettext("_Cancel"));
        if here {
            dialog.add_response("here", &gettext("Only _Here"));
        }
        dialog.add_response("both", &if here { gettext("Here and on _Server") } else { gettext("_Delete") });
        dialog.set_response_appearance("both", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");
        dialog.connect_response(
            None,
            glib::clone!(
                #[weak(rename_to = imp)]
                self,
                move |_, response| {
                    if response == "here" {
                        imp.trash_here();
                    } else if response == "both" {
                        let paths: Vec<PathBuf> = there.iter().chain(&copies).cloned().collect();
                        glib::spawn_future_local(glib::clone!(
                            #[weak]
                            imp,
                            async move {
                                // Nothing goes here when the server refuses
                                match crate::cloud::trash(&paths).await {
                                    Ok(count) => {
                                        if here {
                                            imp.trash_here();
                                        } else {
                                            imp.leave_selection();
                                            imp.toast(&ngettext(
                                                "Moved {} item to the server's trash",
                                                "Moved {} items to the server's trash",
                                                count as u32,
                                            ));
                                        }
                                        crate::cloud::refresh();
                                    }
                                    Err(err) => imp.toast(&gettext("Could not delete: {}").replacen("{}", &err, 1)),
                                }
                            }
                        ));
                    }
                }
            ),
        );
        dialog.present(Some(&*self.obj()));
    }

    fn trash_here(&self) {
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
    pub(super) fn move_selection(&self, album: PathBuf) {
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
    pub(super) fn follow_moves(&self, moves: &[(PathBuf, PathBuf)]) {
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
    pub(super) fn toggle_marked(&self, name: &str) {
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

    pub(super) fn copy_selection_to(&self, album: PathBuf) {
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
    pub(super) fn restore_selection(&self) {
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
    pub(super) fn delete_selection_forever(&self) {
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

    pub(super) fn selected_photos(&self) -> Vec<PathBuf> {
        let items = self.items.borrow().clone();
        let selected = self.selection.borrow();
        items
            .iter()
            .filter(|item| !item.video && selected.contains(&item.path))
            .map(|item| item.path.clone())
            .collect()
    }

    /// Turns the selected photos a quarter turn, keeping their format
    pub(super) fn rotate_selection(&self, right: bool) {
        let here = self.selected_here();
        let mut paths: Vec<PathBuf> = self.selected_photos().into_iter().filter(|path| here.contains(path)).collect();
        if paths.iter().any(|path| crate::raw::is_raw(path)) {
            self.toast(&gettext("RAW photos stay as they are; open one to save a turned copy"));
            paths.retain(|path| !crate::raw::is_raw(path));
        }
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

    /// Asks, then gives the selected photos the adjustments copied in the
    /// editor
    pub(super) fn paste_adjustments(&self) {
        let Some(adjustments) = crate::editing::adjust::copied() else {
            return;
        };
        let here = self.selected_here();
        let paths: Vec<PathBuf> = self.selected_photos().into_iter().filter(|path| here.contains(path)).collect();
        if paths.is_empty() {
            self.toast(&gettext("Only photos on this computer can be adjusted"));
            return;
        }
        let count = paths.len() as u32;
        let dialog = adw::AlertDialog::new(
            Some(&ngettext("Adjust {} Photo?", "Adjust {} Photos?", count).replace("{}", &count.to_string())),
            Some(&gettext("The photos are replaced, and the ones from before go to the trash.")),
        );
        dialog.add_response("cancel", &gettext("_Cancel"));
        dialog.add_response("adjust", &gettext("_Adjust"));
        dialog.set_response_appearance("adjust", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("adjust"));
        dialog.set_close_response("cancel");
        let obj = self.obj();
        dialog.connect_response(
            Some("adjust"),
            glib::clone!(
                #[weak]
                obj,
                move |_, _| {
                    let paths = paths.clone();
                    obj.imp().leave_selection();
                    obj.imp().toast(&gettext("Adjusting photos…"));
                    glib::spawn_future_local(async move {
                        let (mut done, mut failed) = (0, 0);
                        for path in paths {
                            match adjust_file(&path, adjustments).await {
                                Ok(()) => {
                                    Thumbnails::shared().forget(&path);
                                    done += 1;
                                }
                                Err(err) => {
                                    tracing::warn!("Could not adjust a photo: {err}");
                                    failed += 1;
                                }
                            }
                        }
                        let text = ngettext("Adjusted {} photo", "Adjusted {} photos", done)
                            .replace("{}", &done.to_string());
                        let text = if failed == 0 {
                            text
                        } else {
                            let missed = ngettext("{} could not be changed", "{} could not be changed", failed)
                                .replace("{}", &failed.to_string());
                            gettext_f("{}, {}", [text, missed])
                        };
                        obj.imp().toast(&text);
                        obj.rescan();
                    });
                }
            ),
        );
        dialog.present(Some(&*obj));
    }

    /// Renames the selection to one name, numbered in date order
    pub(super) fn rename_selection(&self) {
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
        // Typing goes into the name, not to the search behind
        entry.grab_focus();
    }

    /// Sends the selected photos and videos to the cloud account `id`
    pub(super) fn upload_selection(&self, id: &str) {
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
    pub(in crate::widgets::gallery) fn copies(&self) -> (Rc<HashMap<PathBuf, PathBuf>>, Rc<HashMap<PathBuf, PathBuf>>) {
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
    pub(super) fn export_selection(&self) {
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
            Some(&gettext("Copies are saved to a folder you choose.")),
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
    pub(super) fn add_to_album(&self) {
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
    pub(super) fn import_device(&self) {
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
            Some(&gettext("They are copied into a new folder in your library.")),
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
}
