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
    // Wide enough for the names of the pages in longer languages
    dialog.set_content_width(800);
    dialog.set_search_enabled(true);
    dialog.add(&general_page(&dialog));
    dialog.add(&gallery_page());
    dialog.add(&sync_page());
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
    accent.set_title(&gettext("Accent Color"));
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
    page.add(&more);
    let help = adw::PreferencesGroup::new();
    help.add(&shortcuts);
    page.add(&help);
    page
}

/// The folders the gallery shows, and what it leaves out
fn gallery_page() -> adw::PreferencesPage {
    let settings = LpApplication::default().settings();
    let page = adw::PreferencesPage::new();
    page.set_title(&gettext("Library"));
    page.set_icon_name(Some("glance-library-symbolic"));

    let library = adw::PreferencesGroup::new();
    library.set_title(&gettext("Folders"));
    library.set_description(Some(&gettext(
        "Photos and videos in these folders and the folders inside them show in the library",
    )));
    let add = add_row(&gettext("_Add Folder…"));
    library.add(&add);
    let rows: std::rc::Rc<std::cell::RefCell<Vec<adw::ActionRow>>> = Default::default();
    fill_folders(&library, &rows);
    add.connect_activated(glib::clone!(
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

    // Folders shared by a NAS or another computer, through GNOME
    let network = add_row(&gettext("Add _Network Folder…"));
    network.connect_activated(glib::clone!(
        #[weak]
        library,
        #[strong]
        rows,
        move |row| ask_network_folder(row, &library, &rows)
    ));
    library.add(&network);

    let shown = adw::PreferencesGroup::new();
    shown.set_title(&gettext("Shown"));
    let small = adw::SwitchRow::new();
    small.set_title(&gettext("Skip Icons and Small Images"));
    small.set_subtitle(&gettext("Leaves out pictures under 400 pixels"));
    settings.bind("skip-small-images", &small, "active").build();
    shown.add(&small);
    let videos = adw::SwitchRow::new();
    videos.set_title(&gettext("Show Videos in Library"));
    settings.bind("library-videos", &videos, "active").build();
    shown.add(&videos);
    let text = adw::SwitchRow::new();
    text.set_title(&gettext("Search Text in Photos"));
    text.set_subtitle(&gettext("Reads photos on this computer while it is plugged in; nothing is sent anywhere"));
    settings.bind("search-photo-text", &text, "active").build();
    shown.add(&text);
    let pdfs = adw::SwitchRow::new();
    pdfs.set_title(&gettext("Show All PDF Files as Books"));
    pdfs.set_subtitle(&gettext("Otherwise only those in a folder named Books, Comics or Calibre Library"));
    settings.bind("all-pdfs-are-books", &pdfs, "active").build();
    shown.add(&pdfs);
    let stars = adw::SwitchRow::new();
    stars.set_title(&gettext("Share Favorites With Other Apps"));
    stars.set_subtitle(&gettext(
        "Keeps them as five stars in an XMP file beside each photo, which digiKam, darktable and Immich read",
    ));
    settings.bind("favorites-in-xmp", &stars, "active").build();
    shown.add(&stars);
    let whole = adw::SwitchRow::new();
    whole.set_title(&gettext("Show Whole Photos"));
    whole.set_subtitle(&gettext("Shows each photo in its own shape instead of a cropped square"));
    settings.bind("library-whole-photos", &whole, "active").build();
    shown.add(&whole);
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
        "Sends only a show's or movie's name to TVmaze, iTunes and Wikipedia",
    ));
    LpApplication::default()
        .settings()
        .bind("download-media-info", &download, "active")
        .build();
    internet.add(&download);
    let comics = adw::SwitchRow::new();
    comics.set_title(&gettext("Look Up Comic Descriptions"));
    comics.set_subtitle(&gettext(
        "Sends only a comic's title to AniList, for comics without a description or genres of their own",
    ));
    LpApplication::default()
        .settings()
        .bind("comic-descriptions", &comics, "active")
        .build();
    internet.add(&comics);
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
            remade.clone(),
        ),
        (gettext("Text Found in Photos"), vec![crate::photo_text::dir()], remade),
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
    let buttons = take_buttons(group);
    let folders = crate::library::roots();
    for folder in &folders {
        let row = adw::ActionRow::new();
        // Plain text: a name may have an "&" in it
        row.set_use_markup(false);
        row.set_title(&crate::library::folder_name(folder));
        row.set_subtitle(&crate::library::network_address(folder).unwrap_or_else(|| folder.to_string_lossy().to_string()));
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
    for button in buttons {
        group.add(&button);
    }
}

/// Accounts on photo servers whose photos show in the library, and whether
/// to keep copies of them
fn sync_page() -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    page.set_title(&gettext("Sync"));
    page.set_icon_name(Some("glance-cloud-symbolic"));

    let group = adw::PreferencesGroup::new();
    group.set_title(&gettext("Accounts"));
    group.set_description(Some(&gettext(
        "Photos, videos, comics and books on your servers and in your accounts show in the library",
    )));
    let rows: std::rc::Rc<std::cell::RefCell<Vec<adw::ActionRow>>> = Default::default();
    let add = add_row(&gettext("_Add Account…"));
    group.add(&add);
    fill_accounts(&group, &rows);
    page.add(&group);

    add.connect_activated(glib::clone!(
        #[weak]
        group,
        #[strong]
        rows,
        move |row| add_account(row.upcast_ref(), &group, &rows)
    ));

    page.add(&backup_group());

    let keep = adw::SwitchRow::new();
    keep.set_title(&gettext("Keep Copies on This Computer"));
    keep.set_subtitle(&gettext(
        "Downloads every photo so all of them open without internet, instead of each when it is opened",
    ));
    LpApplication::default().settings().bind("cloud-keep-copies", &keep, "active").build();
    keep.connect_active_notify(|_| crate::cloud::refresh());
    let copies = adw::PreferencesGroup::new();
    copies.set_title(&gettext("Downloads"));
    copies.add(&keep);
    page.add(&copies);
    page
}

/// The account new photos and videos are copied to, and how far it got
fn backup_group() -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    group.set_title(&gettext("Back Up"));
    group.set_description(Some(&gettext(
        "Photos and videos on this computer are copied to the account, and new ones as they come",
    )));
    let account = adw::ComboRow::new();
    account.set_title(&gettext("Back Up To"));
    let status = adw::ActionRow::new();
    status.set_title(&gettext("Status"));
    status.add_css_class("property");
    let spinner = adw::Spinner::new();
    status.add_suffix(&spinner);
    group.add(&account);
    group.add(&status);
    let check = check_row();
    group.add(&check);

    // The choices: off, or each account photos can be sent to
    let ids: std::rc::Rc<std::cell::RefCell<Vec<String>>> = Default::default();
    // Filling the list is not a choice
    let filling = std::rc::Rc::new(std::cell::Cell::new(false));
    let fill = glib::clone!(
        #[weak]
        account,
        #[strong]
        ids,
        #[strong]
        filling,
        #[upgrade_or]
        glib::ControlFlow::Break,
        move || {
            filling.set(true);
            let accounts = crate::cloud::upload_accounts();
            let names = gtk::StringList::new(&[&gettext("Off")]);
            for other in &accounts {
                names.append(&other.label());
            }
            ids.replace(std::iter::once(String::new()).chain(accounts.into_iter().map(|other| other.id)).collect());
            let current = LpApplication::default().settings().string("backup-account");
            account.set_model(Some(&names));
            let position = ids.borrow().iter().position(|id| id == current.as_str()).unwrap_or(0);
            account.set_selected(position as u32);
            account.set_sensitive(ids.borrow().len() > 1);
            filling.set(false);
            glib::ControlFlow::Continue
        }
    );
    let _ = fill();
    crate::cloud::connect_changed(fill);
    account.connect_selected_notify(glib::clone!(
        #[strong]
        ids,
        #[strong]
        filling,
        move |row| {
            if filling.get() {
                return;
            }
            let Some(id) = ids.borrow().get(row.selected() as usize).cloned() else {
                return;
            };
            let settings = LpApplication::default().settings();
            if settings.string("backup-account") != id {
                let _ = settings.set_string("backup-account", &id);
            }
        }
    ));

    let show = glib::clone!(
        #[weak]
        status,
        #[weak]
        check,
        #[weak]
        spinner,
        #[upgrade_or]
        glib::ControlFlow::Break,
        move || {
            let backup = crate::cloud::backup_state();
            let account = crate::cloud::backup_account();
            let on = account.is_some();
            status.set_visible(on || backup.running);
            check.set_visible(!backup.running && account.is_some_and(|account| account.service.checks_backup()));
            spinner.set_visible(backup.running);
            let text = if backup.running && backup.total == 0 {
                gettext("Looking for new files…")
            } else if backup.running {
                gettext("Copying {} of {}")
                    .replacen("{}", &(backup.done + backup.failed + 1).min(backup.total).to_string(), 1)
                    .replacen("{}", &backup.total.to_string(), 1)
            } else if let Some(problem) = backup.problem.filter(|_| backup.failed > 0 || backup.total == 0) {
                if backup.failed > 0 {
                    format!(
                        "{} · {problem}",
                        ngettext("{} file not copied", "{} files not copied", backup.failed as u32)
                    )
                } else {
                    problem
                }
            } else {
                gettext("Up to date")
            };
            status.set_subtitle(&glib::markup_escape_text(&text));
            glib::ControlFlow::Continue
        }
    );
    let _ = show();
    crate::cloud::connect_backup(show.clone());
    let settings = LpApplication::default().settings();
    let handler = settings.connect_changed(Some("backup-account"), move |_, _| {
        let _ = show();
    });
    let handler = std::cell::Cell::new(Some(handler));
    group.connect_destroy(move |_| {
        if let Some(handler) = handler.take() {
            settings.disconnect(handler);
        }
    });
    group
}

/// The last row of a list, which adds to it
fn add_row(title: &str) -> adw::ButtonRow {
    let row = adw::ButtonRow::new();
    row.set_title(title);
    row.set_use_underline(true);
    row.set_start_icon_name(Some("glance-add-symbolic"));
    row
}

/// Takes the buttons of [`add_row`] out of `group`, to put them back at the
/// end of its list
fn take_buttons(group: &adw::PreferencesGroup) -> Vec<adw::ButtonRow> {
    let buttons: Vec<_> = (0..).map_while(|index| group.row(index)).filter_map(|row| row.downcast::<adw::ButtonRow>().ok()).collect();
    for button in &buttons {
        group.remove(button);
    }
    buttons
}

/// Asks for the address of a folder shared by a NAS or another computer
fn ask_network_folder(
    row: &adw::ButtonRow,
    group: &adw::PreferencesGroup,
    rows: &std::rc::Rc<std::cell::RefCell<Vec<adw::ActionRow>>>,
) {
    let dialog = adw::AlertDialog::new(
        Some(&gettext("Add Network Folder")),
        Some(&gettext("The address of a folder shared by a server or another computer.")),
    );
    let entry = gtk::Entry::new();
    // Translators: An example address, "server" and "photos" may be translated
    entry.set_placeholder_text(Some(&gettext("smb://server/photos")));
    entry.set_input_purpose(gtk::InputPurpose::Url);
    entry.set_activates_default(true);
    dialog.set_extra_child(Some(&entry));
    dialog.add_responses(&[("cancel", &gettext("_Cancel")), ("add", &gettext("_Add"))]);
    dialog.set_response_appearance("add", adw::ResponseAppearance::Suggested);
    dialog.set_response_enabled("add", false);
    dialog.set_default_response(Some("add"));
    dialog.set_close_response("cancel");
    entry.connect_changed(glib::clone!(
        #[weak]
        dialog,
        move |entry| dialog.set_response_enabled("add", !entry.text().trim().is_empty())
    ));
    dialog.connect_response(
        Some("add"),
        glib::clone!(
            #[weak]
            row,
            #[weak]
            group,
            #[weak]
            entry,
            #[strong]
            rows,
            move |_, _| add_network_folder(&row, entry.text().trim(), &group, &rows)
        ),
    );
    dialog.present(Some(row));
    entry.grab_focus();
}

/// Connects the folder at `uri`, and adds it to the library
fn add_network_folder(
    row: &adw::ButtonRow,
    uri: &str,
    group: &adw::PreferencesGroup,
    rows: &std::rc::Rc<std::cell::RefCell<Vec<adw::ActionRow>>>,
) {
    let uri = uri.to_string();
    if !["smb://", "sftp://", "nfs://", "ftp://", "ftps://", "dav://", "davs://"].iter().any(|kind| uri.starts_with(kind)) {
        toast(row, &gettext("The address begins with smb://, sftp:// or nfs://"));
        return;
    }
    let file = gio::File::for_uri(&uri);
    let window = row.root().and_downcast::<gtk::Window>();
    let operation = gtk::MountOperation::new(window.as_ref());
    row.set_sensitive(false);
    let connected = glib::clone!(
        #[weak]
        row,
        #[weak]
        group,
        #[strong]
        rows,
        #[strong]
        file,
        move |result: Result<(), glib::Error>| {
            row.set_sensitive(true);
            if let Err(err) = result
                && !err.matches(gio::IOErrorEnum::AlreadyMounted)
            {
                toast(&row, &gettext("Could not connect: {}").replacen("{}", err.message(), 1));
                return;
            }
            let Some(path) = file.path().filter(|path| path.is_dir()) else {
                toast(&row, &gettext("This folder is not there"));
                return;
            };
            let settings = LpApplication::default().settings();
            let mut uris: Vec<String> = settings.strv("network-folders").iter().map(|uri| uri.to_string()).collect();
            if !uris.contains(&uri) {
                uris.push(uri.clone());
                let _ = settings.set_strv("network-folders", uris);
            }
            // Beside the home folder, not in place of it
            let mut folders = crate::library::roots();
            if !folders.contains(&path) {
                folders.push(path);
            }
            set_folders(&folders);
            fill_folders(&group, &rows);
        }
    );
    file.mount_enclosing_volume(gio::MountMountFlags::NONE, Some(&operation), gio::Cancellable::NONE, connected);
}

/// Shows `text` over the preferences
fn toast(widget: &impl IsA<gtk::Widget>, text: &str) {
    if let Some(dialog) = widget.ancestor(adw::PreferencesDialog::static_type()).and_downcast::<adw::PreferencesDialog>() {
        // Plain text, as names may have an "&" in them
        dialog.add_toast(adw::Toast::builder().title(text).use_markup(false).build());
    }
}

/// Asks the server whether the backup is all there, and then offers to free
/// the space its files take here
fn check_row() -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_title(&gettext("Check Backup"));
    row.set_subtitle(&gettext("Asks the server for every file that was copied to it"));
    let check = gtk::Button::with_label(&gettext("Check"));
    check.set_valign(gtk::Align::Center);
    let free = gtk::Button::with_label(&gettext("Free Up Space…"));
    free.set_valign(gtk::Align::Center);
    free.set_visible(false);
    row.add_suffix(&free);
    row.add_suffix(&check);
    check.connect_clicked(glib::clone!(
        #[weak]
        row,
        #[weak]
        free,
        move |button| {
            let Some(account) = crate::cloud::backup_account() else {
                return;
            };
            button.set_sensitive(false);
            free.set_visible(false);
            row.set_subtitle(&gettext("Checking…"));
            glib::spawn_future_local(glib::clone!(
                #[weak]
                row,
                #[weak]
                free,
                #[weak]
                button,
                async move {
                    let sent = crate::cloud::uploaded(&account.id).into_keys().collect();
                    let result = crate::cloud::check_backup(&account, sent).await;
                    button.set_sensitive(true);
                    if crate::cloud::backup_account().as_ref() != Some(&account) {
                        return;
                    }
                    match result {
                        Ok(checked) => {
                            let all = checked.safe.len() + checked.missing.len();
                            row.set_subtitle(&if checked.missing.is_empty() {
                                ngettext("{} file is safe on the server", "All {} files are safe on the server", all as u32)
                            } else {
                                gettext_f(
                                    "{} of {} files are on the server; the others are copied again",
                                    [checked.safe.len().to_string(), all.to_string()],
                                )
                            });
                            if !checked.missing.is_empty() {
                                crate::cloud::send_again(&account, &checked.missing);
                                let paths = checked.missing.iter().map(|path| (path.clone(), None)).collect();
                                glib::spawn_future_local(crate::cloud::back_up(paths));
                            }
                            // Only when the content was compared
                            free.set_visible(checked.by_content && !checked.safe.is_empty());
                        }
                        Err(err) => row.set_subtitle(&glib::markup_escape_text(&err)),
                    }
                }
            ));
        }
    ));
    free.connect_clicked(glib::clone!(
        #[weak]
        row,
        move |button| free_space(button, &row)
    ));
    // What was found is about the account before
    LpApplication::default().settings().connect_changed(
        Some("backup-account"),
        glib::clone!(
            #[weak]
            row,
            #[weak]
            free,
            move |_, _| {
                free.set_visible(false);
                row.set_subtitle(&gettext("Asks the server for every file that was copied to it"));
            }
        ),
    );
    row
}

/// Offers to move backed up photos older than a month to the trash
fn free_space(button: &gtk::Button, row: &adw::ActionRow) {
    const DAYS: i64 = 30;
    let Some(account) = crate::cloud::backup_account() else {
        return;
    };
    glib::spawn_future_local(glib::clone!(
        #[weak]
        button,
        #[weak]
        row,
        async move {
            let sent = crate::cloud::uploaded(&account.id);
            let (old, bytes) = gio::spawn_blocking(move || {
                let limit = glib::real_time() / 1_000_000 - DAYS * 86400;
                let old: Vec<std::path::PathBuf> = crate::library::cached()
                    .into_iter()
                    .filter(|item| item.date < limit && sent.contains_key(&item.path) && item.path.is_file())
                    .map(|item| item.path)
                    .collect();
                let bytes = old.iter().filter_map(|path| std::fs::metadata(path).ok()).map(|meta| meta.len()).sum::<u64>();
                (old, bytes)
            })
            .await
            .unwrap_or_default();
            if old.is_empty() {
                row.set_subtitle(&gettext("No backed up photo here is older than a month"));
                return;
            }
            let dialog = adw::AlertDialog::new(
                Some(&gettext_f("Free Up {}?", [glib::format_size(bytes).to_string()])),
                Some(&ngettext(
                    "{} photo or video older than a month goes to the trash here. It stays on the server and in the library. Each is compared with the server once more first.",
                    "{} photos and videos older than a month go to the trash here. They stay on the server and in the library. Each is compared with the server once more first.",
                    old.len() as u32,
                )),
            );
            dialog.add_response("cancel", &gettext("_Cancel"));
            dialog.add_response("free", &gettext("_Move to Trash"));
            dialog.set_response_appearance("free", adw::ResponseAppearance::Destructive);
            dialog.set_close_response("cancel");
            if dialog.choose_future(Some(&button)).await != "free" {
                return;
            }
            button.set_sensitive(false);
            row.set_subtitle(&gettext("Checking…"));
            // Right before, by content: nothing goes that is not there
            match crate::cloud::check_backup(&account, old).await {
                Ok(checked) if checked.by_content => {
                    let mut moved = 0;
                    for path in &checked.safe {
                        if gio::File::for_path(path).trash_future(glib::Priority::DEFAULT).await.is_ok() {
                            moved += 1;
                        }
                    }
                    row.set_subtitle(&ngettext(
                        "Moved {} file to the trash; empty the trash to free the space",
                        "Moved {} files to the trash; empty the trash to free the space",
                        moved,
                    ));
                }
                Ok(_) => {}
                Err(err) => row.set_subtitle(&glib::markup_escape_text(&err)),
            }
            button.set_sensitive(true);
            button.set_visible(false);
        }
    ));
}

/// One row per cloud account, each with a button to remove it
fn fill_accounts(group: &adw::PreferencesGroup, rows: &std::rc::Rc<std::cell::RefCell<Vec<adw::ActionRow>>>) {
    for row in rows.borrow_mut().drain(..) {
        group.remove(&row);
    }
    let buttons = take_buttons(group);
    for account in crate::cloud::accounts() {
        let row = adw::ActionRow::new();
        row.set_title(account.service.name());
        row.set_subtitle(&glib::markup_escape_text(&account.title()));
        row.add_prefix(&gtk::Image::from_icon_name(account.service.icon()));
        let remove = gtk::Button::from_icon_name("glance-close-symbolic");
        remove.add_css_class("flat");
        remove.set_valign(gtk::Align::Center);
        remove.set_tooltip_text(Some(&gettext("Remove Account")));
        remove.connect_clicked(glib::clone!(
            #[weak]
            group,
            #[strong]
            rows,
            move |button| {
                let confirm = adw::AlertDialog::new(
                    Some(&gettext("Remove Account?")),
                    Some(&gettext(
                        "Its photos no longer show in the library, and the copies on this computer are deleted. The photos on the server are kept.",
                    )),
                );
                confirm.add_responses(&[("cancel", &gettext("_Cancel")), ("remove", &gettext("_Remove"))]);
                confirm.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
                confirm.set_default_response(Some("cancel"));
                let account = account.clone();
                confirm.connect_response(
                    Some("remove"),
                    glib::clone!(
                        #[weak]
                        group,
                        #[strong]
                        rows,
                        move |_, _| {
                            let account = account.clone();
                            glib::spawn_future_local(glib::clone!(
                                #[weak]
                                group,
                                #[strong]
                                rows,
                                async move {
                                    crate::cloud::remove(&account).await;
                                    fill_accounts(&group, &rows);
                                }
                            ));
                        }
                    ),
                );
                confirm.present(Some(button));
            }
        ));
        row.add_suffix(&remove);
        group.add(&row);
        rows.borrow_mut().push(row);
    }
    for button in buttons {
        group.add(&button);
    }
}

/// Lists the services, each with its logo, then asks for the chosen one's
/// server and sign-in, and adds the account once the server accepts it
fn add_account(
    parent: &gtk::Widget,
    group: &adw::PreferencesGroup,
    rows: &std::rc::Rc<std::cell::RefCell<Vec<adw::ActionRow>>>,
) {
    use crate::cloud::Service;

    let dialog = adw::Dialog::new();
    dialog.set_title(&gettext("Add Account"));
    // As tall as the page shown, not as the tallest one
    dialog.set_follows_content_size(true);
    let navigation = adw::NavigationView::new();
    navigation.set_vhomogeneous(false);
    // Always of one width, whatever a page says
    navigation.set_size_request(360, -1);
    let width = adw::Clamp::new();
    width.set_maximum_size(360);
    width.set_child(Some(&navigation));

    let page = adw::PreferencesPage::new();
    for (title, kinds) in [
        (gettext("Photos"), &Service::ALL[..5]),
        (gettext("Storage"), &Service::ALL[5..7]),
        (gettext("Movies, Comics and Books"), &Service::ALL[7..]),
    ] {
        let list = adw::PreferencesGroup::new();
        list.set_title(&title);
        for kind in kinds.iter().copied() {
            let row = adw::ActionRow::new();
            row.set_title(kind.name());
            row.add_prefix(&gtk::Image::from_icon_name(kind.icon()));
            row.add_suffix(&gtk::Image::from_icon_name("glance-right-symbolic"));
            row.set_activatable(true);
            row.connect_activated(glib::clone!(
                #[weak]
                dialog,
                #[weak]
                navigation,
                #[weak]
                group,
                #[strong]
                rows,
                move |_| navigation.push(&account_form(kind, &dialog, &group, &rows))
            ));
            list.add(&row);
        }
        page.add(&list);
    }
    let view = adw::ToolbarView::new();
    let header = adw::HeaderBar::new();
    header.set_show_end_title_buttons(false);
    header.set_show_start_title_buttons(false);
    let cancel = gtk::Button::with_mnemonic(&gettext("_Cancel"));
    cancel.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |_| {
            dialog.close();
        }
    ));
    header.pack_start(&cancel);
    view.add_top_bar(&header);
    let short = adw::Clamp::new();
    short.set_orientation(gtk::Orientation::Vertical);
    // Ends inside the last list, so it shows that there is more below
    short.set_maximum_size(600);
    short.set_tightening_threshold(600);
    short.set_child(Some(&page));
    view.set_content(Some(&short));
    navigation.add(&adw::NavigationPage::new(&view, &gettext("Add Account")));
    dialog.set_child(Some(&width));
    dialog.present(Some(parent));
}

/// The server and sign-in of an account on `kind`; Ente also asks for the
/// code it emails
fn account_form(
    kind: crate::cloud::Service,
    dialog: &adw::Dialog,
    group: &adw::PreferencesGroup,
    rows: &std::rc::Rc<std::cell::RefCell<Vec<adw::ActionRow>>>,
) -> adw::NavigationPage {
    use crate::cloud::Service;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// How far signing in to Ente got
    #[derive(Clone)]
    enum Stage {
        Start,
        EmailCode,
        TwoFactor(String),
        /// The code Dropbox shows, with the secret that goes with it
        DropboxCode(String),
        /// Allowed in the browser, or on another device
        Elsewhere,
    }

    let header = adw::HeaderBar::new();
    header.set_show_end_title_buttons(false);
    header.set_show_start_title_buttons(false);
    let sign_in = gtk::Button::with_mnemonic(&gettext("_Sign In"));
    sign_in.add_css_class("suggested-action");
    header.pack_end(&sign_in);

    let (user_title, password_title, hint) = match kind {
        Service::Immich => (gettext("Email"), gettext("Password or API Key"), gettext("For an API key, leave the email empty. With single sign-on, make one in Immich under Account Settings")),
        Service::Nextcloud => (
            gettext("User Name"),
            gettext("App Password"),
            gettext("Sign in with the browser, or make an app password in Nextcloud under Settings, Security"),
        ),
        Service::PhotoPrism => (
            gettext("User Name"),
            gettext("Password"),
            gettext("For a server without sign-in, leave both empty"),
        ),
        Service::Ente => (
            gettext("Email"),
            gettext("Password"),
            gettext("Ente emails you a code to sign in. For Ente's own servers, leave the address empty"),
        ),
        Service::WebDav => (
            gettext("User Name"),
            gettext("Password"),
            gettext("The address of the folder with your photos, as in https://nas.example/dav/photos"),
        ),
        Service::S3 => (
            gettext("Access Key"),
            gettext("Secret Key"),
            gettext("The address of the bucket, as in https://s3.example/photos. Works with Garage, MinIO, Backblaze and others"),
        ),
        Service::Jellyfin => (
            gettext("User Name"),
            gettext("Password"),
            gettext("Or leave both empty and use Quick Connect. Movies and shows play from the server"),
        ),
        Service::Komga => (
            gettext("Email"),
            gettext("Password or API Key"),
            gettext("For an API key, leave the email empty. Where you stopped reading is kept on the server"),
        ),
        Service::Kavita => (
            String::new(),
            gettext("API Key"),
            gettext("The API key is in Kavita under Settings, Account. Where you stopped reading is kept on the server"),
        ),
        Service::Dropbox => (
            String::new(),
            String::new(),
            gettext("Sign in to Dropbox in your browser and allow Blick, then paste the code Dropbox shows"),
        ),
    };
    let fields = adw::PreferencesGroup::new();
    fields.set_description(Some(&hint));
    let url = adw::EntryRow::new();
    url.set_title(&gettext("Server Address"));
    url.set_input_purpose(gtk::InputPurpose::Url);
    fields.add(&url);
    let user = adw::EntryRow::new();
    user.set_title(&user_title);
    fields.add(&user);
    let password = adw::PasswordEntryRow::new();
    password.set_title(&password_title);
    fields.add(&password);
    let code = adw::EntryRow::new();
    code.set_input_purpose(gtk::InputPurpose::Digits);
    code.set_visible(false);
    fields.add(&code);
    // What went wrong, under the fields
    let problem = gtk::Label::new(None);
    problem.add_css_class("error");
    problem.set_wrap(true);
    problem.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    problem.set_xalign(0.);
    problem.set_margin_top(12);
    problem.set_accessible_role(gtk::AccessibleRole::Alert);
    problem.set_visible(false);
    fields.add(&problem);
    // Kavita's key says who it is
    user.set_visible(kind != Service::Kavita);
    // Signing in without a password here
    let elsewhere = adw::ButtonRow::new();
    elsewhere.set_visible(matches!(kind, Service::Nextcloud | Service::Jellyfin));
    elsewhere.set_title(&if kind == Service::Jellyfin { gettext("Use Quick Connect") } else { gettext("Sign In With Browser") });
    let other = adw::PreferencesGroup::new();
    other.add(&elsewhere);
    // An empty group would still take its space
    other.set_visible(elsewhere.get_visible());
    // Dropbox signs in on its own page
    if kind == Service::Dropbox {
        url.set_visible(false);
        user.set_visible(false);
        password.set_visible(false);
        code.set_input_purpose(gtk::InputPurpose::FreeForm);
        sign_in.set_label(&gettext("_Open Dropbox"));
        sign_in.set_use_underline(true);
        sign_in.set_sensitive(crate::cloud::dropbox_ready());
        if !crate::cloud::dropbox_ready() {
            fields.set_description(Some(&gettext("This copy of Blick was built without Dropbox")));
        }
    }
    let page = adw::PreferencesPage::new();
    page.add(&fields);
    page.add(&other);
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&page));
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&toasts));

    let stage = Rc::new(RefCell::new(Stage::Start));
    elsewhere.connect_activated(glib::clone!(
        #[weak]
        sign_in,
        #[strong]
        stage,
        move |_| {
            if sign_in.is_sensitive() {
                stage.replace(Stage::Elsewhere);
                sign_in.emit_clicked();
            }
        }
    ));
    sign_in.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        url,
        #[weak]
        user,
        #[weak]
        password,
        #[weak]
        code,
        #[weak]
        toasts,
        #[weak]
        problem,
        #[weak]
        group,
        #[strong]
        rows,
        #[strong]
        stage,
        move |button| {
            problem.set_visible(false);
            if !matches!(kind, Service::Ente | Service::Dropbox) && url.text().trim().is_empty() {
                url.grab_focus();
                return;
            }
            let label = button.label().unwrap_or_default();
            let spinner = adw::SpinnerPaintable::new(Some(button));
            button.set_child(Some(&gtk::Image::from_paintable(Some(&spinner))));
            button.set_sensitive(false);
            let (address, name, secret, typed) = (url.text(), user.text(), password.text(), code.text());
            let current = stage.borrow().clone();
            let elsewhere = matches!(current, Stage::Elsewhere);
            glib::spawn_future_local(glib::clone!(
                #[weak]
                dialog,
                #[weak]
                button,
                #[weak]
                code,
                #[weak]
                toasts,
                #[weak]
                problem,
                #[weak]
                group,
                #[strong]
                rows,
                #[strong]
                stage,
                async move {
                    use crate::cloud::EnteStep;
                    // Done, or the next step to ask for
                    let result: Result<Option<Stage>, String> = match (kind, current) {
                        (Service::Jellyfin, Stage::Elsewhere) => {
                            stage.replace(Stage::Start);
                            match crate::cloud::quick_connect(&address).await {
                                Ok(quick) => {
                                    toasts.add_toast(
                                        adw::Toast::builder()
                                            .title(gettext_f("Enter {} in Jellyfin under Quick Connect", [&quick.code]))
                                            .timeout(0)
                                            .build(),
                                    );
                                    crate::cloud::quick_connect_finish(quick).await.map(|()| None)
                                }
                                Err(err) => Err(err),
                            }
                        }
                        (_, Stage::Elsewhere) => {
                            stage.replace(Stage::Start);
                            match crate::cloud::nextcloud_browser(&address).await {
                                Ok(login) => {
                                    let window = button.root().and_downcast::<gtk::Window>();
                                    gtk::UriLauncher::new(&login.page).launch(
                                        window.as_ref(),
                                        gio::Cancellable::NONE,
                                        |_| {},
                                    );
                                    crate::cloud::nextcloud_browser_finish(login).await.map(|()| None)
                                }
                                Err(err) => Err(err),
                            }
                        }
                        (Service::Dropbox, Stage::Start) => {
                            let (address, verifier) = crate::cloud::dropbox_start();
                            let window = button.root().and_downcast::<gtk::Window>();
                            gtk::UriLauncher::new(&address).launch(
                                window.as_ref(),
                                gio::Cancellable::NONE,
                                |_| {},
                            );
                            Ok(Some(Stage::DropboxCode(verifier)))
                        }
                        (Service::Dropbox, Stage::DropboxCode(verifier)) => {
                            crate::cloud::dropbox_finish(&typed, &verifier).await.map(|()| None)
                        }
                        (Service::Ente, Stage::Start) => crate::cloud::ente_send_code(&address, &name)
                            .await
                            .map(|()| Some(Stage::EmailCode)),
                        (Service::Ente, Stage::EmailCode) => {
                            match crate::cloud::ente_verify(&address, &name, &secret, &typed).await {
                                Ok(EnteStep::Done) => Ok(None),
                                Ok(EnteStep::TwoFactor(session)) => Ok(Some(Stage::TwoFactor(session))),
                                Err(err) => Err(err),
                            }
                        }
                        (Service::Ente, Stage::TwoFactor(session)) => {
                            crate::cloud::ente_two_factor(&address, &name, &secret, &session, &typed)
                                .await
                                .map(|()| None)
                        }
                        _ => crate::cloud::add(kind, &address, &name, &secret).await.map(|_| None),
                    };
                    let ready = |label: &str| {
                        button.set_label(label);
                        button.set_use_underline(true);
                        button.set_sensitive(true);
                    };
                    let tell = |err: &str| {
                        problem.set_label(err);
                        problem.set_visible(true);
                    };
                    match result {
                        Ok(None) => {
                            fill_accounts(&group, &rows);
                            dialog.close();
                        }
                        Ok(Some(next)) => {
                            code.set_title(&match next {
                                Stage::TwoFactor(_) => gettext("Code from Authenticator App"),
                                Stage::DropboxCode(_) => gettext("Code from Dropbox"),
                                _ => gettext("Code from Email"),
                            });
                            code.set_text("");
                            code.set_visible(true);
                            code.grab_focus();
                            if matches!(next, Stage::EmailCode) {
                                toasts.add_toast(adw::Toast::new(&gettext("Ente emailed you a code")));
                            }
                            stage.replace(next);
                            ready(&gettext("_Verify"));
                        }
                        Err(err) => {
                            ready(&label);
                            // A certificate the server made itself: the user
                            // decides, and tries again
                            if let Some(certificate) = crate::cloud::take_refused() {
                                if ask_trust(&button, &certificate).await {
                                    match crate::cloud::trust(&certificate) {
                                        Ok(()) => {
                                            if elsewhere {
                                                stage.replace(Stage::Elsewhere);
                                            }
                                            button.emit_clicked();
                                        }
                                        Err(err) => tell(&err),
                                    }
                                }
                                return;
                            }
                            tell(&err);
                        }
                    }
                }
            ));
        }
    ));
    // Enter in a field signs in, as the button does
    for entry in [&url, &user, password.upcast_ref::<adw::EntryRow>(), &code] {
        entry.connect_entry_activated(glib::clone!(
            #[weak]
            sign_in,
            move |_| {
                if sign_in.is_sensitive() {
                    sign_in.emit_clicked();
                }
            }
        ));
    }
    let page = adw::NavigationPage::new(&view, kind.name());
    // Typing starts in the first field
    page.connect_shown(glib::clone!(
        #[weak]
        url,
        #[weak]
        code,
        move |_| {
            if url.is_visible() {
                url.grab_focus();
            } else if code.is_visible() {
                code.grab_focus();
            }
        }
    ));
    page
}

/// Asks whether to trust a certificate the system does not
async fn ask_trust(parent: &gtk::Button, certificate: &crate::cloud::Untrusted) -> bool {
    let dialog = adw::AlertDialog::new(
        Some(&gettext("Trust This Server?")),
        Some(&gettext_f(
            "{} uses a certificate of its own, which nobody vouches for. Compare this fingerprint with the one on your server:",
            [&certificate.server],
        )),
    );
    let fingerprint = gtk::Label::new(Some(&certificate.fingerprint));
    fingerprint.set_wrap(true);
    fingerprint.set_wrap_mode(gtk::pango::WrapMode::Char);
    fingerprint.set_selectable(true);
    // Not marked from the start
    fingerprint.set_can_focus(false);
    fingerprint.add_css_class("monospace");
    dialog.set_extra_child(Some(&fingerprint));
    dialog.add_response("cancel", &gettext("_Cancel"));
    dialog.add_response("trust", &gettext("_Trust"));
    dialog.set_response_appearance("trust", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog.choose_future(Some(parent)).await == "trust"
}
