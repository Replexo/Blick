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

//! The sidebar

use super::*;
use crate::library::Shelf;

impl LpGallery {
    /// Sidebar entries: library, videos, screenshots, albums, the
    /// pinned albums and the devices
    pub(in crate::widgets::gallery) fn fill_sidebar(&self) {
        let items = self.items.borrow().clone();
        // Photos
        let mut sources = vec![Source::Library, Source::Favorites];
        // People, when a photo server knows them
        if crate::cloud::accounts().iter().any(|account| crate::cloud::knows_people(account.service)) {
            sources.push(Source::People);
        }
        if items.iter().any(|item| is_memory(item) && library::shelf(&item.path).is_none()) {
            sources.push(Source::Memories);
        }
        if let Some(dir) = library::screenshots_dir() {
            sources.push(Source::Screenshots(dir));
        }
        // Videos
        let first_video = sources.len();
        sources.push(Source::Videos);
        if items.iter().any(library::is_movie) {
            sources.push(Source::Movies);
        }
        if items.iter().any(|item| library::episode(&item.path).is_some()) {
            sources.push(Source::Shows);
        }
        // Reading: comics and manga, when there are some
        let first_reading = sources.len();
        for (shelf, source) in [
            (Shelf::Comics, Source::Comics),
            (Shelf::Books, Source::Books),
            (Shelf::Audiobooks, Source::Audiobooks),
        ] {
            if items.iter().any(|item| library::shelf(&item.path) == Some(shelf)) {
                sources.push(source);
            }
        }
        // Places
        let first_place = sources.len();
        sources.push(Source::Map);
        sources.push(Source::Places);
        // Albums, the pinned ones under them
        let first_album = sources.len();
        sources.push(Source::Albums);
        let pinned: Vec<PathBuf> = settings()
            .strv("pinned-albums")
            .iter()
            .map(|path| PathBuf::from(path.as_str()))
            .filter(|path| path.is_dir())
            .collect();
        sources.extend(pinned.into_iter().map(Source::Album));
        sources.extend(smart_albums().into_iter().map(|(name, _)| Source::Smart(name)));
        // Cloud accounts, each with its whole library
        let first_cloud = sources.len();
        // but films, comics and books are on their own pages
        sources.extend(
            crate::cloud::accounts().iter().filter(|account| account.service.has_photos()).map(|account| Source::Cloud(account.dir())),
        );
        let first_device = sources.len();
        let mut device_icons = HashMap::new();
        if let Some(volumes) = self.volumes.borrow().as_ref() {
            let mounts = volumes.mounts();
            // iPhones: GNOME opens only an app's documents over AFC, and
            // the camera view often lists nothing; the photos are in
            // DCIM of the whole storage, which is opened here
            let afc_host = |mount: &gio::Mount| {
                let root = mount.root();
                (root.uri_scheme().as_deref() == Some("afc")).then(|| {
                    let uri = root.uri().to_string();
                    uri["afc://".len()..].split('/').next().unwrap_or_default().to_owned()
                })
            };
            let mut iphones = HashSet::new();
            for mount in &mounts {
                let Some(host) = afc_host(mount) else { continue };
                let id = host.split(':').next().unwrap_or_default().to_owned();
                if host.contains(':') {
                    if self.afc_opened.borrow_mut().insert(id.clone())
                        && !mounts.iter().any(|other| afc_host(other).as_deref() == Some(id.as_str()))
                    {
                        gio::File::for_uri(&format!("afc://{id}/")).mount_enclosing_volume(
                            gio::MountMountFlags::NONE,
                            None::<&gio::MountOperation>,
                            None::<&gio::Cancellable>,
                            |_| {},
                        );
                    }
                } else if mount.root().path().is_some_and(|path| path.join("DCIM").is_dir()) {
                    iphones.insert(id.replace('-', ""));
                }
            }
            for mount in mounts {
                if mount.is_shadowed() || !(mount.can_unmount() || mount.can_eject()) {
                    continue;
                }
                let root = mount.root();
                let Some(path) = root.path() else {
                    continue;
                };
                let scheme = root.uri_scheme().unwrap_or_default();
                if scheme == "afc" {
                    // Only the whole storage, shown as its photos
                    let dcim = path.join("DCIM");
                    if afc_host(&mount).is_some_and(|host| host.contains(':')) || !dcim.is_dir() {
                        continue;
                    }
                    device_icons.insert(dcim.clone(), ("glance-phone-symbolic", mount.name().to_string()));
                    sources.push(Source::Device(dcim));
                    continue;
                }
                // The empty camera view of an iPhone shown above
                let uri = root.uri().to_string();
                if scheme == "gphoto2" && iphones.iter().any(|id| uri.contains(id.as_str())) {
                    continue;
                }
                let icon = match scheme.as_str() {
                    "gphoto2" => "glance-camera-symbolic",
                    "mtp" => "glance-phone-symbolic",
                    // A phone mounted by other tools, such as ifuse,
                    // goes by its name
                    _ if mount.name().to_lowercase().contains("phone") => "glance-phone-symbolic",
                    _ if mount.can_eject() => "glance-usb-symbolic",
                    _ => "glance-storage-symbolic",
                };
                device_icons.insert(path.clone(), (icon, mount.name().to_string()));
                sources.push(Source::Device(path));
            }
        }
        // More: the rarely used ones, folded away unless opened
        sources.push(Source::More);
        let first_more = sources.len();
        for kind in library::Kind::ALL {
            if items.iter().any(|item| library::is_kind(item, kind)) {
                sources.push(Source::Kind(kind));
            }
        }
        sources.push(Source::Duplicates);
        sources.push(Source::Trash);
        let more_open = settings().boolean("sidebar-more-open");

        // The page shown stays, also one without a row of its own such as
        // an album or a place; only a device that went away goes back
        let current = self.source.borrow().clone().unwrap_or(Source::Library);
        let device_gone = matches!(current, Source::Device(_)) && !sources.contains(&current);
        let selected = if device_gone { Source::Library } else { current };
        self.sidebar.remove_all();
        let mut headers = HashMap::new();
        let mut select = None;
        for (index, source) in sources.iter().enumerate() {
            let (icon, label) = match source {
                Source::Library => ("glance-library-symbolic", gettext("Library")),
                Source::Favorites => ("glance-heart-symbolic", gettext("Favorites")),
                Source::Recent => ("glance-clock-symbolic", gettext("Recently Added")),
                Source::Duplicates => ("glance-duplicates-symbolic", gettext("Duplicates")),
                Source::Hidden => ("glance-hidden-symbolic", gettext("Hidden")),
                Source::Trash => ("glance-trash-symbolic", gettext("Recently Deleted")),
                Source::Memories => ("glance-calendar-symbolic", gettext("On This Day")),
                Source::Kind(kind) => match kind {
                    library::Kind::Panorama => ("glance-panorama-symbolic", gettext("Panoramas")),
                    library::Kind::Sphere => ("glance-sphere-symbolic", gettext("360° Photos")),
                    library::Kind::Animated => ("glance-gif-symbolic", gettext("Animated")),
                    library::Kind::Raw => ("glance-raw-symbolic", gettext("RAW")),
                    library::Kind::MotionPhoto => ("glance-live-symbolic", gettext("Motion Photos")),
                },
                Source::Videos => ("glance-video-symbolic", gettext("Videos")),
                Source::Movies => ("glance-movie-symbolic", gettext("Movies")),
                Source::Comics | Source::ComicSeries(_) => ("glance-comics-symbolic", gettext("Comics")),
                Source::Books => ("glance-book-symbolic", gettext("Books")),
                Source::Audiobooks => ("glance-headphones-symbolic", gettext("Audiobooks")),
                Source::People | Source::Person(_) => ("glance-people-symbolic", gettext("People")),
                Source::Shows | Source::Show(_) => ("glance-tv-symbolic", gettext("TV Shows")),
                Source::Screenshots(_) => ("glance-screenshots-symbolic", gettext("Screenshots")),
                Source::Albums => ("glance-albums-symbolic", gettext("All Albums")),
                Source::More => ("", gettext("More")),
                Source::Map => ("glance-map-symbolic", gettext("Map")),
                Source::Places => ("glance-places-symbolic", gettext("Places")),
                Source::Area { .. } | Source::Place(_) => ("glance-places-symbolic", gettext("Places")),
                Source::Album(dir) => ("glance-folder-symbolic", file_name(dir)),
                Source::ServerAlbum(_) => ("glance-albums-symbolic", gettext("Albums")),
                Source::Smart(name) => ("glance-search-symbolic", name.clone()),
                Source::Cloud(dir) => cloud_name(dir),
                Source::Device(path) => device_icons
                    .get(path)
                    .map(|(icon, name)| (*icon, name.clone()))
                    .unwrap_or(("glance-storage-symbolic", file_name(path))),
            };
            let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            let row = gtk::ListBoxRow::new();
            if *source == Source::More {
                // A disclosure row: the arrow first, so it reads as
                // something to open, not as a group's name
                let arrow = gtk::Image::from_icon_name(if more_open {
                    "glance-chevron-down-symbolic"
                } else {
                    "glance-right-symbolic"
                });
                arrow.add_css_class("dimmed");
                row_box.append(&arrow);
                let text = gtk::Label::new(Some(&label));
                text.add_css_class("dimmed");
                text.set_halign(gtk::Align::Start);
                text.set_hexpand(true);
                row_box.append(&text);
                row.set_selectable(false);
                row.add_css_class("sidebar-more");
                row.set_tooltip_text(Some(&if more_open { gettext("Fold") } else { gettext("Show More") }));
            } else {
                // Pinned and smart albums: just their names, under All Albums
                if !matches!(source, Source::Album(_) | Source::Smart(_)) {
                    row_box.append(&gtk::Image::from_icon_name(icon));
                }
                let text = gtk::Label::new(Some(&label));
                text.set_ellipsize(gtk::pango::EllipsizeMode::End);
                row_box.append(&text);
            }
            row.set_child(Some(&row_box));
            // Pinned and smart albums sit under All Albums
            if matches!(source, Source::Album(_) | Source::Smart(_)) {
                row_box.set_margin_start(28);
                row.add_css_class("pinned-album");
            }
            // The More group shows its rows only when opened
            if index >= first_more && !more_open && *source != selected {
                row.set_visible(false);
            }
            // Each group named, with space before it and no lines
            let header = if index == 0 {
                Some(Some(gettext("Photos")))
            } else if index == first_video {
                Some(Some(gettext("Videos")))
            } else if index == first_reading && first_reading < first_place {
                Some(Some(gettext("Reading")))
            } else if index == first_place {
                Some(Some(gettext("Places")))
            } else if index == first_album {
                Some(Some(gettext("Albums")))
            } else if index == first_cloud && first_cloud < first_device {
                Some(Some(gettext("Synced")))
            // Devices only when there are some before the More row
            } else if index == first_device && first_device + 1 < first_more {
                Some(Some(gettext("Devices")))
            } else if index + 1 == first_more {
                // Space above the More row, which names itself
                Some(None)
            } else {
                None
            };
            if let Some(title) = header {
                headers.insert(index, title);
            }
            // Pinned albums are unpinned from their menu, and smart ones
            // removed
            let entry = match source {
                Source::Album(dir) => Some((gettext("_Unpin"), "gallery.unpin", dir.to_string_lossy().to_variant())),
                Source::Smart(name) => {
                    Some((gettext("_Remove Smart Album"), "gallery.remove-smart-album", name.to_variant()))
                }
                _ => None,
            };
            if let Some((label, action, target)) = entry {
                let menu = gio::Menu::new();
                menu.append(Some(&label), Some(&gio::Action::print_detailed_name(action, Some(&target))));
                let popover = gtk::PopoverMenu::from_model(Some(&menu));
                popover.set_parent(&row);
                popover.set_has_arrow(false);
                // Goes with the row, when the sidebar is filled again
                row.connect_destroy(glib::clone!(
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
                row.add_controller(click);
            }
            self.sidebar.append(&row);
            if *source == selected {
                select = Some(row);
            }
        }
        self.sources.replace(sources);
        self.sidebar_headers.replace(headers);
        self.more_index.set(usize::MAX);
        self.sidebar.invalidate_headers();
        self.source.replace(Some(selected));
        self.sidebar.select_row(select.as_ref());
        if device_gone {
            self.refresh();
        }
    }
}
