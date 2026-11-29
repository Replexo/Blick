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

//! Preferences: style and accent colour, the gallery's folders, and what
//! goes to the internet

use adw::prelude::*;

use crate::application::LpApplication;
use crate::deps::*;
use crate::util::gettext::*;

pub fn present(parent: Option<&gtk::Window>) {
    let dialog = adw::PreferencesDialog::new();
    dialog.set_search_enabled(true);
    dialog.add(&general_page(&dialog));
    dialog.add(&gallery_page());
    dialog.add(&privacy_page(&dialog));
    dialog.present(parent);
}

/// Style and accent colour, the default app, updates and shortcuts
fn general_page(dialog: &adw::PreferencesDialog) -> adw::PreferencesPage {
    let settings = LpApplication::default().settings();
    let page = adw::PreferencesPage::new();
    page.set_title(&gettext("General"));
    page.set_icon_name(Some("preferences-system-symbolic"));

    // Appearance: the style as three pictures, then the accent colour
    let appearance = adw::PreferencesGroup::new();
    appearance.set_title(&gettext("Appearance"));
    let styles = gtk::Box::new(gtk::Orientation::Horizontal, 18);
    styles.set_halign(gtk::Align::Center);
    styles.set_margin_top(18);
    styles.set_margin_bottom(14);
    let mut first: Option<gtk::ToggleButton> = None;
    for (name, label) in [
        ("system", gettext("Follow System")),
        ("light", gettext("Light")),
        ("dark", gettext("Dark")),
    ] {
        let preview = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        preview.add_css_class("style-preview");
        preview.add_css_class(name);
        let side = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        side.add_css_class("side");
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        content.add_css_class("content");
        content.set_hexpand(true);
        preview.append(&side);
        preview.append(&content);
        let caption = gtk::Label::new(Some(&label));
        caption.add_css_class("caption-heading");
        let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
        column.append(&preview);
        column.append(&caption);
        let button = gtk::ToggleButton::new();
        button.set_child(Some(&column));
        button.add_css_class("style-choice");
        button.set_tooltip_text(Some(&label));
        button.set_group(first.as_ref());
        first.get_or_insert_with(|| button.clone());
        button.set_active(settings.string("appearance") == name);
        let settings = settings.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                let _ = settings.set_string("appearance", name);
            }
        });
        styles.append(&button);
    }
    let style_row = gtk::ListBoxRow::new();
    style_row.set_activatable(false);
    style_row.set_child(Some(&styles));
    appearance.add(&style_row);

    let accent = adw::ActionRow::new();
    accent.set_title(&gettext("Accent Colour"));
    // The colours in a row of their own under the name, so they never wrap
    let swatches = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    swatches.set_halign(gtk::Align::Center);
    swatches.set_margin_top(4);
    swatches.set_margin_bottom(14);
    let colours = [
        ("system", gettext("Follow System")),
        ("blue", gettext("Blue")),
        ("teal", gettext("Teal")),
        ("green", gettext("Green")),
        ("yellow", gettext("Yellow")),
        ("orange", gettext("Orange")),
        ("red", gettext("Red")),
        ("pink", gettext("Pink")),
        ("purple", gettext("Purple")),
        ("slate", gettext("Slate")),
    ];
    let current = settings.string("accent-color");
    let name_of = |key: &str| {
        colours
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, label)| label.clone())
            .unwrap_or_default()
    };
    accent.set_subtitle(&name_of(&current));
    let mut first: Option<gtk::ToggleButton> = None;
    for (name, label) in colours.iter().cloned() {
        let button = gtk::ToggleButton::new();
        button.add_css_class("accent-swatch");
        button.add_css_class(&format!("accent-{name}"));
        button.set_tooltip_text(Some(&label));
        button.update_property(&[gtk::accessible::Property::Label(&label)]);
        button.set_valign(gtk::Align::Center);
        button.set_group(first.as_ref());
        first.get_or_insert_with(|| button.clone());
        button.set_active(current == name);
        let settings = settings.clone();
        let row = accent.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                let _ = settings.set_string("accent-color", name);
                row.set_subtitle(&label);
            }
        });
        swatches.append(&button);
    }
    appearance.add(&accent);
    let swatch_row = gtk::ListBoxRow::new();
    swatch_row.set_activatable(false);
    swatch_row.set_child(Some(&swatches));
    appearance.add(&swatch_row);
    page.add(&appearance);

    // Default app
    let default = adw::PreferencesGroup::new();
    default.set_title(&gettext("Default App"));
    let row = adw::ActionRow::new();
    row.set_title(&gettext("Default Photo Viewer and Video Player"));
    row.set_subtitle(&gettext("Open photos and videos from Files in Blick"));
    let make = gtk::Button::with_label(&gettext("Make Default"));
    make.set_valign(gtk::Align::Center);
    let show_state = |button: &gtk::Button| {
        use crate::default_app::{Kind, is_available, is_default};
        let done = is_default(Kind::Image) && is_default(Kind::Video);
        button.set_label(&if done { gettext("Default") } else { gettext("Make Default") });
        button.set_sensitive(is_available() && !done);
    };
    show_state(&make);
    make.connect_clicked(move |button| {
        for kind in [crate::default_app::Kind::Image, crate::default_app::Kind::Video] {
            if let Err(err) = crate::default_app::make_default(kind) {
                tracing::warn!("Could not make Blick the default app: {err:#}");
            }
        }
        show_state(button);
    });
    row.add_suffix(&make);
    default.add(&row);
    page.add(&default);

    // Updates and shortcuts
    let more = adw::PreferencesGroup::new();
    more.set_title(&gettext("Updates"));
    let updates = adw::SwitchRow::new();
    updates.set_title(&gettext("Remind About Updates"));
    updates.set_subtitle(&gettext("Tells when a new version is out on GitHub"));
    settings.bind("update-notifications", &updates, "active").build();
    more.add(&updates);
    let shortcuts = adw::ActionRow::new();
    shortcuts.set_title(&gettext("Keyboard Shortcuts"));
    shortcuts.set_activatable(true);
    shortcuts.add_suffix(&gtk::Image::from_icon_name("glance-right-symbolic"));
    shortcuts.connect_activated(glib::clone!(
        #[weak]
        dialog,
        move |_| {
            dialog.close();
            LpApplication::default().activate_action("shortcuts", None);
        }
    ));
    more.add(&shortcuts);
    page.add(&more);
    page
}

/// The folders the gallery shows, and what it leaves out
fn gallery_page() -> adw::PreferencesPage {
    let settings = LpApplication::default().settings();
    let page = adw::PreferencesPage::new();
    page.set_title(&gettext("Gallery"));
    page.set_icon_name(Some("glance-library-symbolic"));

    let library = adw::PreferencesGroup::new();
    library.set_title(&gettext("Folders"));
    library.set_description(Some(&gettext(
        "Photos and videos in these folders and the folders inside them show in the gallery",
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

    let shown = adw::PreferencesGroup::new();
    shown.set_title(&gettext("Library"));
    let small = adw::SwitchRow::new();
    small.set_title(&gettext("Skip Icons and Small Images"));
    small.set_subtitle(&gettext("Leaves out pictures under 400 pixels"));
    settings.bind("skip-small-images", &small, "active").build();
    shown.add(&small);
    let videos = adw::SwitchRow::new();
    videos.set_title(&gettext("Show Videos in Library"));
    settings.bind("library-videos", &videos, "active").build();
    shown.add(&videos);
    let sort = adw::ComboRow::new();
    sort.set_title(&gettext("Sort By"));
    let orders = [
        ("newest", gettext("Newest First")),
        ("oldest", gettext("Oldest First")),
        ("name", gettext("Name")),
        ("size", gettext("Size")),
        ("type", gettext("Type")),
    ];
    let labels: Vec<&str> = orders.iter().map(|(_, label)| label.as_str()).collect();
    sort.set_model(Some(&gtk::StringList::new(&labels)));
    let current = settings.string("gallery-sort");
    sort.set_selected(orders.iter().position(|(name, _)| *name == current.as_str()).unwrap_or(0) as u32);
    sort.connect_selected_notify(glib::clone!(
        #[strong]
        settings,
        move |row| {
            if let Some((name, _)) = orders.get(row.selected() as usize) {
                let _ = settings.set_string("gallery-sort", name);
            }
        }
    ));
    shown.add(&sort);
    page.add(&shown);
    page
}

/// What goes to the internet, and the space Blick's caches take
fn privacy_page(dialog: &adw::PreferencesDialog) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    page.set_title(&gettext("Privacy"));
    page.set_icon_name(Some("glance-locked-symbolic"));

    let internet = adw::PreferencesGroup::new();
    internet.set_title(&gettext("Internet"));
    let download = adw::SwitchRow::new();
    download.set_title(&gettext("Download Posters and Episode Names"));
    download.set_subtitle(&gettext(
        "Sends only a show's or film's name to TVmaze, iTunes and Wikipedia",
    ));
    LpApplication::default()
        .settings()
        .bind("download-media-info", &download, "active")
        .build();
    internet.add(&download);
    page.add(&internet);

    let storage = adw::PreferencesGroup::new();
    storage.set_title(&gettext("Storage"));
    // An edit that hides something, saved over the photo, leaves the hidden
    // part in the kept original; this turns keeping them off
    let keep = adw::SwitchRow::new();
    keep.set_title(&gettext("Keep Originals of Edited Photos"));
    keep.set_subtitle(&gettext(
        "Lets Revert to Original undo an edit. The originals stay on this computer, so a blurred face is still in them",
    ));
    LpApplication::default()
        .settings()
        .bind("keep-originals", &keep, "active")
        .build();
    storage.add(&keep);
    let cache = glib::user_cache_dir().join("blick");
    let remade = gettext("They are made again when needed, which takes a moment the next time.");
    for (title, dirs, body) in [
        (gettext("Thumbnails"), vec![cache.join("thumbnails"), cache.join("frames")], remade.clone()),
        (
            gettext("Posters and Episode Names"),
            vec![cache.join("posters-2"), cache.join("media-info")],
            remade,
        ),
        (
            gettext("Originals of Edited Photos"),
            vec![crate::library::originals_dir()],
            gettext("Edited photos can no longer be reverted to the original."),
        ),
    ] {
        let row = adw::ActionRow::new();
        row.set_title(&title);
        row.set_subtitle(&gettext("Counting…"));
        let clear = gtk::Button::with_label(&gettext("Clear"));
        clear.add_css_class("destructive-action");
        clear.add_css_class("flat");
        clear.set_valign(gtk::Align::Center);
        row.add_suffix(&clear);
        show_size(&row, &clear, dirs.clone());
        clear.connect_clicked(glib::clone!(
            #[weak]
            dialog,
            #[weak]
            row,
            move |clear| {
                let confirm = adw::AlertDialog::new(
                    Some(&gettext_f("Clear {}?", [title.clone()])),
                    Some(&body),
                );
                confirm.add_response("cancel", &gettext("_Cancel"));
                confirm.add_response("clear", &gettext("_Clear"));
                confirm.set_response_appearance("clear", adw::ResponseAppearance::Destructive);
                confirm.set_default_response(Some("cancel"));
                let dirs = dirs.clone();
                confirm.connect_response(
                    Some("clear"),
                    glib::clone!(
                        #[weak]
                        row,
                        #[weak]
                        clear,
                        move |_, _| {
                            for dir in &dirs {
                                let _ = std::fs::remove_dir_all(dir);
                            }
                            show_size(&row, &clear, dirs.clone());
                        }
                    ),
                );
                confirm.present(Some(&dialog));
            }
        ));
        storage.add(&row);
    }
    page.add(&storage);
    page
}

/// The size of the files in `dirs` as the row's subtitle, counted in the
/// background; Clear only when there is something to clear
fn show_size(row: &adw::ActionRow, clear: &gtk::Button, dirs: Vec<std::path::PathBuf>) {
    let row = row.downgrade();
    let clear = clear.downgrade();
    glib::spawn_future_local(async move {
        let bytes = gio::spawn_blocking(move || dirs.iter().map(|dir| dir_size(dir)).sum::<u64>())
            .await
            .unwrap_or(0);
        if let (Some(row), Some(clear)) = (row.upgrade(), clear.upgrade()) {
            row.set_subtitle(&glib::format_size(bytes));
            clear.set_sensitive(bytes > 0);
        }
    });
}

fn dir_size(dir: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.metadata() {
            Ok(meta) if meta.is_dir() => dir_size(&entry.path()),
            Ok(meta) => meta.len(),
            Err(_) => 0,
        })
        .sum()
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
