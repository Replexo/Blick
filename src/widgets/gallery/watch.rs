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

//! Watches the library's folders, so new, changed and deleted files show
//! without scanning everything again

use super::*;

/// Folders watched at most, as the system allows only so many
const MOST_FOLDERS: usize = 8192;
/// After the last change, before the changed folders are read
const SETTLE: std::time::Duration = std::time::Duration::from_millis(1500);
/// A full scan older than this is made again when the library is shown, for
/// folders on drives and servers that tell nothing
const SCAN_AGAIN: std::time::Duration = std::time::Duration::from_secs(600);

#[derive(Default)]
pub(super) struct Watch {
    monitors: RefCell<HashMap<PathBuf, gio::FileMonitor>>,
    /// Whether every folder of the library is watched
    complete: Cell<bool>,
    /// Folders with changes not read yet
    changed: RefCell<HashSet<PathBuf>>,
    waiting: RefCell<Option<glib::SourceId>>,
    pub(super) scanned: Cell<Option<std::time::Instant>>,
}

impl LpGallery {
    /// Shows the library again: scanned only when a change may have gone
    /// unseen
    pub fn show_library(&self) {
        let watch = &self.imp().watch;
        let fresh = watch.scanned.get().is_some_and(|time| time.elapsed() < SCAN_AGAIN);
        if !(watch.complete.get() && fresh) {
            self.load();
        }
    }

    /// Watches the folders the last scan read, and no others
    pub(super) fn watch_folders(&self) {
        let folders = library::folders();
        let watch = &self.imp().watch;
        let wanted: HashSet<&PathBuf> = folders.iter().take(MOST_FOLDERS).collect();
        let mut complete = folders.len() <= MOST_FOLDERS;
        let mut monitors = watch.monitors.borrow_mut();
        monitors.retain(|dir, monitor| {
            let keep = wanted.contains(dir);
            if !keep {
                monitor.cancel();
            }
            keep
        });
        for dir in wanted {
            if monitors.contains_key(dir) {
                continue;
            }
            let monitor = match gio::File::for_path(dir)
                .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
            {
                Ok(monitor) => monitor,
                Err(err) => {
                    tracing::debug!("Could not watch a folder: {err}");
                    complete = false;
                    continue;
                }
            };
            let folder = dir.clone();
            monitor.connect_changed(glib::clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, file, other, event| {
                    if concerns(file, event) || other.is_some_and(|other| concerns(other, event)) {
                        obj.folder_changed(&folder);
                    }
                }
            ));
            monitors.insert(dir.clone(), monitor);
        }
        tracing::debug!("Watching {} folders, all of them: {complete}", monitors.len());
        watch.complete.set(complete);
    }

    fn folder_changed(&self, folder: &Path) {
        let watch = &self.imp().watch;
        watch.changed.borrow_mut().insert(folder.to_path_buf());
        // Many files at once, such as a copied album, are read once
        if let Some(waiting) = watch.waiting.take() {
            waiting.remove();
        }
        let source = glib::timeout_add_local_once(
            SETTLE,
            glib::clone!(
                #[weak(rename_to = obj)]
                self,
                move || {
                    obj.imp().watch.waiting.take();
                    obj.read_changed();
                }
            ),
        );
        watch.waiting.replace(Some(source));
    }

    /// Reads the changed folders again, once no other scan goes on
    pub(super) fn read_changed(&self) {
        let imp = self.imp();
        if imp.watch.changed.borrow().is_empty() || imp.scanning.replace(true) {
            return;
        }
        let changed: Vec<PathBuf> = imp.watch.changed.take().into_iter().collect();
        let known = imp.items.borrow().as_ref().clone();
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let scanned = gio::spawn_blocking(move || library::scan_changed(&known, changed)).await;
                obj.scan_done(scanned.ok());
            }
        ));
    }
}

/// Whether a change to `file` may change the library
fn concerns(file: &gio::File, event: gio::FileMonitorEvent) -> bool {
    use gio::FileMonitorEvent as Event;
    let Some(path) = file.path() else {
        return false;
    };
    if path.file_name().is_none_or(|name| name.to_string_lossy().starts_with('.')) {
        return false;
    }
    let media = library::is_media(&path) || library::shelf(&path).is_some();
    match event {
        // Written to the end; a new folder has nothing written
        Event::ChangesDoneHint => media,
        Event::Created => !media && path.is_dir(),
        // A folder that is gone can not be told from a file
        Event::Deleted | Event::MovedIn | Event::MovedOut | Event::Renamed => {
            media || path.is_dir() || path.extension().is_none()
        }
        _ => false,
    }
}
