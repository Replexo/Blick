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

/// Accounts on photo servers whose photos show in the library, and whether
/// to keep copies of them
fn sync_page() -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    page.set_title(&gettext("Sync"));
    page.set_icon_name(Some("glance-cloud-symbolic"));

    let group = adw::PreferencesGroup::new();
    group.set_title(&gettext("Accounts"));
    group.set_description(Some(&gettext(
        "Photos and videos in your Immich, Nextcloud, PhotoPrism, Ente or Dropbox account show in the gallery",
    )));
    let rows: std::rc::Rc<std::cell::RefCell<Vec<adw::ActionRow>>> = Default::default();
    fill_accounts(&group, &rows);
    page.add(&group);

    let add = adw::ButtonRow::new();
    add.set_title(&gettext("_Add Account"));
    add.set_use_underline(true);
    add.set_start_icon_name(Some("glance-add-symbolic"));
    add.connect_activated(glib::clone!(
        #[weak]
        group,
        #[strong]
        rows,
        move |row| add_account(row.upcast_ref(), &group, &rows)
    ));
    let adding = adw::PreferencesGroup::new();
    adding.add(&add);
    page.add(&adding);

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
        spinner,
        #[upgrade_or]
        glib::ControlFlow::Break,
        move || {
            let backup = crate::cloud::backup_state();
            let on = crate::cloud::backup_account().is_some();
            status.set_visible(on || backup.running);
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

/// One row per cloud account, each with a button to remove it
fn fill_accounts(group: &adw::PreferencesGroup, rows: &std::rc::Rc<std::cell::RefCell<Vec<adw::ActionRow>>>) {
    for row in rows.borrow_mut().drain(..) {
        group.remove(&row);
    }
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
                        "Its photos no longer show in the gallery, and the copies on this computer are deleted. The photos on the server are kept.",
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
    dialog.set_content_width(420);
    dialog.set_content_height(440);
    let navigation = adw::NavigationView::new();

    let list = adw::PreferencesGroup::new();
    for kind in Service::ALL {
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
    let page = adw::PreferencesPage::new();
    page.add(&list);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&page));
    navigation.add(&adw::NavigationPage::new(&view, &gettext("Add Account")));
    dialog.set_child(Some(&navigation));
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
    }

    let header = adw::HeaderBar::new();
    let sign_in = gtk::Button::with_mnemonic(&gettext("_Sign In"));
    sign_in.add_css_class("suggested-action");
    header.pack_end(&sign_in);

    let (user_title, password_title, hint) = match kind {
        Service::Immich => (gettext("Email"), gettext("Password or API Key"), gettext("For an API key, leave the email empty")),
        Service::Nextcloud => (
            gettext("User Name"),
            gettext("App Password"),
            gettext("Make an app password in Nextcloud under Settings, Security"),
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
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&page));
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&toasts));

    let stage = Rc::new(RefCell::new(Stage::Start));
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
        group,
        #[strong]
        rows,
        #[strong]
        stage,
        move |button| {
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
                group,
                #[strong]
                rows,
                #[strong]
                stage,
                async move {
                    use crate::cloud::EnteStep;
                    // Done, or the next step to ask for
                    let result: Result<Option<Stage>, String> = match (kind, current) {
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
                            // Plain text: an address may have an "&" in it
                            toasts.add_toast(adw::Toast::builder().title(&err).use_markup(false).build());
                            ready(&label);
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
