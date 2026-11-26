// Copyright (c) 2026 Blick contributors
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

//! Preferences: video playback

use adw::prelude::*;

use crate::application::LpApplication;
use crate::deps::*;
use crate::util::gettext::*;

pub fn present(parent: Option<&gtk::Window>) {
    let dialog = adw::PreferencesDialog::new();
    dialog.set_search_enabled(false);

    let page = adw::PreferencesPage::new();
    page.set_title(&gettext("General"));
    page.set_icon_name(Some("preferences-system-symbolic"));

    // Appearance
    let appearance = adw::PreferencesGroup::new();
    appearance.set_title(&gettext("Appearance"));
    let style = adw::ComboRow::new();
    style.set_title(&gettext("Style"));
    let choices = [
        ("system", gettext("Follow System")),
        ("light", gettext("Light")),
        ("dark", gettext("Dark")),
    ];
    let labels: Vec<&str> = choices.iter().map(|(_, label)| label.as_str()).collect();
    style.set_model(Some(&gtk::StringList::new(&labels)));
    let settings = LpApplication::default().settings();
    let current = settings.string("appearance");
    style.set_selected(
        choices
            .iter()
            .position(|(name, _)| *name == current.as_str())
            .unwrap_or(2) as u32,
    );
    style.connect_selected_notify(move |row| {
        if let Some((name, _)) = choices.get(row.selected() as usize) {
            let _ = settings.set_string("appearance", name);
        }
    });
    appearance.add(&style);
    page.add(&appearance);

    // Library folders for the gallery
    let library = adw::PreferencesGroup::new();
    library.set_title(&gettext("Gallery Folders"));
    library.set_description(Some(&gettext(
        "The gallery shows the photos and videos in these folders and the folders inside them",
    )));
    let add = gtk::Button::from_icon_name("glance-add-symbolic");
    add.add_css_class("flat");
    add.set_tooltip_text(Some(&gettext("Add Folder")));
    library.set_header_suffix(Some(&add));
    let rows: std::rc::Rc<std::cell::RefCell<Vec<adw::ActionRow>>> = Default::default();
    fill_folders(&library, &rows);
    add.connect_clicked(glib::clone!(
        #[weak]
        library,
        #[strong]
        rows,
        move |button| {
            let chooser = gtk::FileDialog::new();
            chooser.set_title(&gettext("Add Folder"));
            let window = button.root().and_downcast::<gtk::Window>();
            chooser.select_folder(
                window.as_ref(),
                gio::Cancellable::NONE,
                glib::clone!(
                    #[weak]
                    library,
                    #[strong]
                    rows,
                    move |result| {
                        let Some(path) = result.ok().and_then(|folder| folder.path()) else {
                            return;
                        };
                        // The first folder chosen replaces the whole home folder
                        let chosen = LpApplication::default().settings().strv("library-folders");
                        let mut folders =
                            if chosen.is_empty() { Vec::new() } else { crate::library::roots() };
                        if !folders.contains(&path) {
                            folders.push(path);
                        }
                        set_folders(&folders);
                        fill_folders(&library, &rows);
                    }
                ),
            );
        }
    ));
    page.add(&library);

    // Posters and episode names from the internet
    let media = adw::PreferencesGroup::new();
    media.set_title(&gettext("Films and Series"));
    let download = adw::SwitchRow::new();
    download.set_title(&gettext("Download Posters and Episode Names"));
    download.set_subtitle(&gettext(
        "The names of films and shows are looked up on TVmaze and the iTunes Store",
    ));
    LpApplication::default()
        .settings()
        .bind("download-media-info", &download, "active")
        .build();
    media.add(&download);
    page.add(&media);

    // Videos
    let videos = adw::PreferencesGroup::new();
    videos.set_title(&gettext("Videos"));
    let autoplay = adw::SwitchRow::new();
    autoplay.set_title(&gettext("Play Next Video Automatically"));
    autoplay.set_subtitle(&gettext("When a video ends, the next video in the folder starts"));
    LpApplication::default()
        .settings()
        .bind("autoplay-next", &autoplay, "active")
        .build();
    videos.add(&autoplay);
    page.add(&videos);

    dialog.add(&page);
    dialog.present(parent);
}

fn set_folders(folders: &[std::path::PathBuf]) {
    let list: Vec<String> = folders.iter().map(|dir| dir.to_string_lossy().to_string()).collect();
    let _ = LpApplication::default().settings().set_strv("library-folders", list);
}

/// One row per gallery folder, each with a button to remove it
fn fill_folders(
    group: &adw::PreferencesGroup,
    rows: &std::rc::Rc<std::cell::RefCell<Vec<adw::ActionRow>>>,
) {
    for row in rows.borrow_mut().drain(..) {
        group.remove(&row);
    }
    let folders = crate::library::roots();
    for folder in &folders {
        let row = adw::ActionRow::new();
        row.set_title(&folder.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default());
        row.set_subtitle(&folder.to_string_lossy());
        if folders.len() > 1 {
            let remove = gtk::Button::from_icon_name("glance-close-symbolic");
            remove.add_css_class("flat");
            remove.set_valign(gtk::Align::Center);
            remove.set_tooltip_text(Some(&gettext("Remove Folder")));
            let folder = folder.clone();
            remove.connect_clicked(glib::clone!(
                #[weak]
                group,
                #[strong]
                rows,
                move |_| {
                    let folders: Vec<_> =
                        crate::library::roots().into_iter().filter(|x| *x != folder).collect();
                    set_folders(&folders);
                    fill_folders(&group, &rows);
                }
            ));
            row.add_suffix(&remove);
        }
        group.add(&row);
        rows.borrow_mut().push(row);
    }
}
