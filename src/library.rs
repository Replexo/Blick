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

//! The photos and videos in the home folder, for the gallery
//!
//! Each item gets the date it was taken, from the photo's EXIF data or else
//! the file's modification time, and its GPS position when the photo has one.
//! The list is cached, so the gallery shows it at once and refreshes after.

use std::collections::HashMap;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::deps::*;
use gio::prelude::*;

const IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "heic", "heif", "avif", "gif", "tif", "tiff", "bmp", "jxl",
    "svg", "ico", "tga", "qoi", "exr",
];
pub const VIDEO_EXTENSIONS: &[&str] = &["mp4", "m4v", "mkv", "webm", "mov", "avi", "ogv", "3gp"];

/// Sound files; those in a folder for audiobooks are audiobooks
pub const AUDIO_EXTENSIONS: &[&str] = &["m4b", "mp3", "m4a", "opus", "ogg", "oga", "flac"];

/// Folders whose PDFs are books, in the languages Blick speaks and as
/// Calibre names its own
const BOOK_FOLDERS: &[&str] = &[
    "books", "ebooks", "e-books", "calibre library", "comics", "manga", "bücher", "libros", "livres", "livros", "книги",
    "książki", "kitaplar",
];
const AUDIOBOOK_FOLDERS: &[&str] = &[
    "audiobooks", "audio books", "hörbücher", "audiolibros", "livres audio", "audiolivros", "аудиокниги", "audiobooki",
    "sesli kitaplar",
];

/// Whether a file on a server called `path` is one the library shows
pub fn is_shown(path: &Path) -> bool {
    is_media(path) && !matches!(lower_extension(path).as_str(), "svg" | "ico")
        || match lower_extension(path).as_str() {
            "epub" | "m4b" => true,
            "pdf" => inside_folder(path, BOOK_FOLDERS),
            other if AUDIO_EXTENSIONS.contains(&other) => inside_folder(path, AUDIOBOOK_FOLDERS),
            _ => crate::comic::is_comic(path),
        }
}

pub fn is_video_name(path: &Path) -> bool {
    VIDEO_EXTENSIONS.contains(&lower_extension(path).as_str())
}

/// The MIME type of a file called `name` with GIO's `content_type`. Windows
/// knows types only by extension and often lacks videos, so there the name
/// decides for them
pub fn mime_type(content_type: Option<&str>, name: &Path) -> Option<String> {
    let mime = content_type.and_then(gio::content_type_get_mime_type).map(String::from);
    #[cfg(windows)]
    if is_video_name(name) && !mime.as_deref().is_some_and(|mime| mime.starts_with("video/")) {
        return Some(format!("video/{}", lower_extension(name)));
    }
    #[cfg(not(windows))]
    let _ = name;
    mime
}

/// Whether `path` is somewhere inside a folder with one of `names`
fn inside_folder(path: &Path, names: &[&str]) -> bool {
    path.ancestors().skip(1).filter_map(|dir| dir.file_name()).any(|name| {
        let name = name.to_string_lossy().to_lowercase();
        names.contains(&name.as_str())
    })
}

/// What `path` is, when it has a page of its own and is not among the photos
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shelf {
    Comics,
    Books,
    Audiobooks,
}

pub fn shelf(path: &Path) -> Option<Shelf> {
    // Asked of every photo on every page: read without making a new string
    let extension = path.extension()?.to_str()?;
    let is = |list: &[&str]| list.iter().any(|known| extension.eq_ignore_ascii_case(known));
    if is(crate::comic::EXTENSIONS) {
        Some(Shelf::Comics)
    } else if is(&["epub", "pdf"]) {
        Some(Shelf::Books)
    } else if is(AUDIO_EXTENSIONS) {
        Some(Shelf::Audiobooks)
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    /// When it was taken, in seconds since 1970 in local time
    pub date: i64,
    pub video: bool,
    /// Latitude and longitude
    pub location: Option<(f64, f64)>,
    /// File modification time, to see if the cached entry is still right,
    /// and for Recently Added
    pub modified: i64,
    /// Width and height, of JPEG photos
    pub size: Option<(u32, u32)>,
    /// Length of a video, in seconds
    pub duration: Option<u32>,
    /// An iPhone Live Photo, whose video is a .MOV next to it
    pub live: bool,
}

/// The folders the library is made of
pub fn roots() -> Vec<PathBuf> {
    // Other folders, separated by colons, instead of Pictures and Videos
    if let Some(dirs) = std::env::var_os("BLICK_LIBRARY_DIRS") {
        return std::env::split_paths(&dirs).collect();
    }
    // The folders chosen in Preferences, even when a drive is not there,
    // so the gallery does not fall back to the whole home folder
    let chosen: Vec<PathBuf> = gio::Settings::new(crate::config::APP_ID)
        .strv("library-folders")
        .iter()
        .map(|dir| PathBuf::from(dir.as_str()))
        .collect();
    if !chosen.is_empty() {
        return outermost(chosen);
    }
    // Everything in the home folder that is not hidden
    vec![glib::home_dir()]
}

/// `dirs` without the ones inside another, which would be scanned twice
fn outermost(dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut kept: Vec<PathBuf> = Vec::new();
    for dir in &dirs {
        if !dirs.iter().any(|other| other != dir && dir.starts_with(other)) && !kept.contains(dir) {
            kept.push(dir.clone());
        }
    }
    kept
}

/// Folders the scan leaves out: code projects and build output, which hold
/// icons rather than photos, and the caches and metadata of apps and media
/// servers such as Jellyfin, which hold thousands of posters and faces
fn skipped_folder(path: &Path, name: &str) -> bool {
    matches!(
        name,
        "node_modules" | "target" | "__pycache__" | "venv" | "cache" | "Cache" | "caches" | "metadata" | "Metadata"
    )
        || name.starts_with("builddir")
        || path.join(".git").exists()
        || path.join(".nomedia").exists()
        || hidden_on_windows(path, name)
}

/// Windows hides folders with a flag rather than a dot, among them AppData,
/// which holds the caches of every app
fn hidden_on_windows(path: &Path, name: &str) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;
        name.eq_ignore_ascii_case("AppData")
            || std::fs::metadata(path).is_ok_and(|metadata| metadata.file_attributes() & HIDDEN_OR_SYSTEM != 0)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, name);
        false
    }
}

fn cache_path() -> PathBuf {
    // Version 2 keeps the size too; version 5 the size as shown, turned,
    // of every format and of videos
    glib::user_cache_dir().join("blick").join("library-5.tsv")
}

/// The cached library, from the last scan
pub fn cached() -> Vec<Item> {
    let Ok(file) = std::fs::File::open(cache_path()) else {
        return Vec::new();
    };
    std::io::BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let path = PathBuf::from(parts.next()?);
            let modified = parts.next()?.parse().ok()?;
            let date = parts.next()?.parse().ok()?;
            // 2 marks a Live Photo's still
            let kind = parts.next()?;
            let video = kind == "1";
            let live = kind == "2";
            let size = match (parts.next(), parts.next()) {
                (Some(width), Some(height)) => width.parse().ok().zip(height.parse().ok()),
                _ => None,
            }
            .filter(|(width, _)| *width > 0);
            let duration = parts.next()?.parse().ok().filter(|seconds| *seconds > 0);
            let location = match (parts.next(), parts.next()) {
                (Some(lat), Some(lon)) => lat.parse().ok().zip(lon.parse().ok()),
                _ => None,
            };
            Some(Item { path, date, video, location, modified, size, duration, live })
        })
        .collect()
}

fn save(items: &[Item]) {
    let path = cache_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let temp = path.with_extension("tsv.new");
    let Ok(file) = std::fs::File::create(&temp) else {
        return;
    };
    let mut out = std::io::BufWriter::new(file);
    for item in items {
        let Some(path) = item.path.to_str() else {
            continue;
        };
        let (width, height) = item.size.unwrap_or((0, 0));
        let location = item
            .location
            .map_or(String::new(), |(lat, lon)| format!("\t{lat}\t{lon}"));
        let _ = writeln!(
            out,
            "{path}\t{}\t{}\t{}\t{width}\t{height}\t{}{location}",
            item.modified,
            item.date,
            if item.video { 1 } else if item.live { 2 } else { 0 },
            item.duration.unwrap_or(0)
        );
    }
    if out.flush().is_ok() {
        let _ = std::fs::rename(temp, path);
    }
}

/// Walks the library folders; blocks, so it runs on a worker thread
///
/// Files that did not change since `known` keep their entry, so only new
/// photos are read.
pub fn scan(known: &[Item]) -> Vec<Item> {
    let start = std::time::Instant::now();
    let (mut items, folders) = walk(roots(), known);
    *FOLDERS.lock().unwrap() = folders;
    // Photos in the cloud, from the lists of the last sync
    let cloud = crate::cloud::items();
    if !cloud.is_empty() {
        items.extend(cloud);
        items.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| b.path.cmp(&a.path)));
    }
    tracing::debug!("Library scanned: {} items in {:?}", items.len(), start.elapsed());
    if items != known {
        save(&items);
    }
    items
}

/// The folders the last scan read, for watching them
static FOLDERS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

pub fn folders() -> Vec<PathBuf> {
    FOLDERS.lock().unwrap().clone()
}

/// Reads only the folders in `changed` and what is inside them again; the
/// rest of `known` stays as it is
pub fn scan_changed(known: &[Item], changed: Vec<PathBuf>) -> Vec<Item> {
    let changed = outermost(changed);
    let inside = |path: &Path| changed.iter().any(|dir| path.starts_with(dir));
    let (scanned, found) = walk(changed.clone(), known);
    let mut items: Vec<Item> = known
        .iter()
        .filter(|item| crate::cloud::is_remote(&item.path) || !inside(&item.path))
        .cloned()
        .collect();
    items.extend(scanned);
    items.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| b.path.cmp(&a.path)));
    let mut folders = FOLDERS.lock().unwrap();
    folders.retain(|dir| !inside(dir));
    folders.extend(found);
    drop(folders);
    if items != known {
        save(&items);
    }
    items
}

/// Walks `roots`, such as a camera or memory card, without the cache
pub fn scan_roots(roots: Vec<PathBuf>, known: &[Item]) -> Vec<Item> {
    walk(roots, known).0
}

/// The media in `roots`, newest first, and every folder read for them
fn walk(roots: Vec<PathBuf>, known: &[Item]) -> (Vec<Item>, Vec<PathBuf>) {
    let known: HashMap<&Path, &Item> = known.iter().map(|item| (item.path.as_path(), item)).collect();
    let mut items = Vec::new();
    let mut folders = Vec::new();
    // Folders seen, so a symbolic link back up does not loop
    let mut seen: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    let mut stack = roots;
    let all_pdfs = gio::Settings::new(crate::config::APP_ID).boolean("all-pdfs-are-books");
    let mut new = Vec::new();
    // Cloud photos come from their lists, not from walking their folder
    let cloud = crate::cloud::root();
    while let Some(dir) = stack.pop() {
        if dir.starts_with(&cloud) {
            continue;
        }
        if !seen.insert(std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone())) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        folders.push(dir);
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            // A link to a folder, such as Pictures on another disk
            let is_dir = file_type.is_dir() || (file_type.is_symlink() && path.is_dir());
            if is_dir {
                if !skipped_folder(&path, &name.to_string_lossy()) {
                    stack.push(path);
                }
                continue;
            }
            let extension = path
                .extension()
                .map(|x| x.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let video = VIDEO_EXTENSIONS.contains(&extension.as_str());
            let raw = crate::raw::EXTENSIONS.contains(&extension.as_str());
            let audio = AUDIO_EXTENSIONS.contains(&extension.as_str());
            // PDFs are mostly letters and bills, and sound files music:
            // only those kept in a folder for books are
            let comic = match extension.as_str() {
                "epub" | "m4b" => true,
                "pdf" => all_pdfs || inside_folder(&path, BOOK_FOLDERS),
                _ if audio => inside_folder(&path, AUDIOBOOK_FOLDERS),
                other => crate::comic::EXTENSIONS.contains(&other),
            };
            if !video && !raw && !comic && !IMAGE_EXTENSIONS.contains(&extension.as_str()) {
                continue;
            }
            // Covers that Calibre and audiobooks keep beside each book
            if !video
                && !comic
                && path.file_stem().is_some_and(|stem| stem.eq_ignore_ascii_case("cover") || stem.eq_ignore_ascii_case("folder"))
                && (inside_folder(&path, BOOK_FOLDERS) || inside_folder(&path, AUDIOBOOK_FOLDERS))
            {
                continue;
            }
            // Icons and drawings are not photos
            if matches!(extension.as_str(), "svg" | "ico") {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            // Tiny images: icons, emoji, website parts
            if !video
                && !comic
                && metadata.len() < MIN_PHOTO_BYTES
                && SKIP_SMALL.load(std::sync::atomic::Ordering::Relaxed)
            {
                continue;
            }
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |time| time.as_secs() as i64);
            if let Some(item) = known.get(path.as_path()).filter(|item| item.modified == modified) {
                if !is_small(item.size) {
                    items.push((*item).clone());
                }
                continue;
            }
            // New or changed: read below, several at a time
            new.push(NewFile { path, modified, video, raw, comic, audio, png: extension == "png" });
        }
    }
    items.extend(read_new_files(new));
    // An iPhone Live Photo's video sits next to it as a .MOV with the
    // same name; the photo plays it, so it does not show twice
    let movs: std::collections::HashSet<PathBuf> = items
        .iter()
        .filter(|item| item.video && is_mov(&item.path))
        .map(|item| item.path.with_extension(""))
        .collect();
    let mut stills = std::collections::HashSet::new();
    for item in &mut items {
        item.live = !item.video && is_live_still(&item.path) && movs.contains(&item.path.with_extension(""));
        if item.live {
            stills.insert(item.path.with_extension(""));
        }
    }
    if !stills.is_empty() {
        items.retain(|item| !(item.video && is_mov(&item.path) && stills.contains(&item.path.with_extension(""))));
    }
    // Newest first
    items.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| b.path.cmp(&a.path)));
    (items, folders)
}

/// A file the library does not know yet, or that changed
struct NewFile {
    path: PathBuf,
    modified: i64,
    video: bool,
    raw: bool,
    comic: bool,
    audio: bool,
    png: bool,
}

/// Reads the date, place and size of `files`, on as many threads as the
/// computer has cores, up to eight: reading is mostly waiting for the disk
fn read_new_files(files: Vec<NewFile>) -> Vec<Item> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(1, 8)).min(files.len().div_ceil(16).max(1));
    if threads <= 1 {
        return files.into_iter().filter_map(read_new_file).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let files: Vec<std::sync::Mutex<Option<NewFile>>> = files.into_iter().map(|file| std::sync::Mutex::new(Some(file))).collect();
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut read = Vec::new();
                    loop {
                        let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(slot) = files.get(index) else { break };
                        if let Some(file) = slot.lock().unwrap().take()
                            && let Some(item) = read_new_file(file)
                        {
                            read.push(item);
                        }
                    }
                    read
                })
            })
            .collect();
        workers.into_iter().flat_map(|worker| worker.join().unwrap_or_default()).collect()
    })
}

/// The library's entry for a new file, or none for a picture too small to
/// be a photo
fn read_new_file(file: NewFile) -> Option<Item> {
    let NewFile { path, modified, video, raw, comic, audio, png } = file;
    // Comics and books: a cover, read when shown, and the date of the
    // file; audiobooks have a length too
    if comic {
        let duration = if audio { video_info(&path).0 } else { None };
        return Some(Item {
            date: local_seconds(modified),
            path,
            video: false,
            location: None,
            modified,
            size: None,
            duration,
            live: false,
        });
    }
    let (taken, location, mut size) = if video {
        (None, None, None)
    } else if raw {
        read_raw(&path)
    } else {
        read_exif(&path)
    };
    if png {
        size = png_size(&path);
    }
    // Other formats, from their header, so the library knows their shape
    if size.is_none() && !video {
        size = gtk::gdk_pixbuf::Pixbuf::file_info(&path)
            .and_then(|(_, width, height)| Some((u32::try_from(width).ok()?, u32::try_from(height).ok()?)));
    }
    if is_small(size) {
        return None;
    }
    let (duration, video_size) = if video { video_info(&path) } else { (None, None) };
    if video {
        size = video_size;
    }
    Some(Item {
        date: taken.unwrap_or_else(|| local_seconds(modified)),
        path,
        video,
        location,
        modified,
        size,
        duration,
        live: false,
    })
}

fn lower_extension(path: &Path) -> String {
    path.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn is_mov(path: &Path) -> bool {
    lower_extension(path) == "mov"
}

/// A photo type a Live Photo's still comes in
fn is_live_still(path: &Path) -> bool {
    matches!(lower_extension(path).as_str(), "heic" | "heif" | "jpg" | "jpeg")
}

/// Where the originals of edited photos are kept, so an edit can be
/// undone later, as Apple Photos' Revert to Original does
pub fn originals_dir() -> PathBuf {
    glib::user_data_dir().join("blick").join("originals")
}

/// The kept original of the photo at `path`, if it was edited
pub fn kept_original(path: &Path) -> Option<PathBuf> {
    let kept = original_slot(path)?;
    kept.is_file().then_some(kept)
}

fn original_slot(path: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let hash = glib::compute_checksum_for_string(glib::ChecksumType::Sha1, real.to_string_lossy().as_ref())?;
    let extension = lower_extension(&real);
    Some(originals_dir().join(if extension.is_empty() { hash.to_string() } else { format!("{hash}.{extension}") }))
}

/// Copies the photo at `path` aside before its first edit is saved over
/// it; later edits keep the first original
pub fn keep_original(path: &Path) -> std::io::Result<()> {
    let slot = original_slot(path).ok_or_else(|| std::io::Error::other("no name for the original"))?;
    if slot.is_file() {
        return Ok(());
    }
    std::fs::create_dir_all(originals_dir())?;
    let partial = slot.with_extension("part");
    std::fs::copy(path, &partial)?;
    std::fs::rename(&partial, &slot)
}

/// Forgets the kept original of `path`
pub fn forget_original(path: &Path) {
    if let Some(slot) = original_slot(path) {
        let _ = std::fs::remove_file(slot);
    }
}

/// The .MOV of an iPhone Live Photo, next to the photo
pub fn live_photo_video(path: &Path) -> Option<PathBuf> {
    if !is_live_still(path) {
        return None;
    }
    ["MOV", "mov"].into_iter().map(|extension| path.with_extension(extension)).find(|x| x.is_file())
}

fn marked_path(name: &str) -> PathBuf {
    glib::user_data_dir().join("blick").join(name)
}

/// Favourite photos and videos, one path per line
pub fn favorites() -> std::collections::HashSet<PathBuf> {
    marked("favorites")
}

pub fn save_favorites(favorites: &std::collections::HashSet<PathBuf>) {
    save_marked("favorites", favorites);
}

/// Paths kept in the list `name`: favorites, archive or hidden
pub fn marked(name: &str) -> std::collections::HashSet<PathBuf> {
    std::fs::read_to_string(marked_path(name))
        .map(|text| text.lines().filter(|line| !line.is_empty()).map(PathBuf::from).collect())
        .unwrap_or_default()
}

pub fn save_marked(name: &str, favorites: &std::collections::HashSet<PathBuf>) {
    let path = marked_path(name);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text: String = favorites
        .iter()
        .filter_map(|path| path.to_str())
        .map(|path| format!("{path}\n"))
        .collect();
    let temp = path.with_extension("new");
    if std::fs::write(&temp, text).is_ok() {
        let _ = std::fs::rename(temp, path);
    }
}

/// The folder screenshots are saved to, in the user's language
pub fn screenshots_dir() -> Option<PathBuf> {
    let pictures = glib::user_special_dir(glib::UserDirectory::Pictures)?;
    // GNOME names it with its own translation of "Screenshots"; other
    // desktops mostly use the English name
    let translated = glib::dgettext(Some("gnome-shell"), "Screenshots").to_string();
    [translated.as_str(), "Screenshots", "Screenshot"]
        .into_iter()
        .map(|name| pictures.join(name))
        .find(|dir| dir.is_dir())
}

/// Whether `dir` or a folder in it has a photo or video, looking only a
/// few levels deep
fn holds_media(dir: &Path) -> bool {
    fn look(dir: &Path, depth: u32) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                if depth > 0 && !skipped_folder(&path, &name) && look(&path, depth - 1) {
                    return true;
                }
            } else if is_media(&path) {
                return true;
            }
        }
        false
    }
    look(dir, 2)
}

/// Where new albums go: Pictures, when the home folder is the library
pub fn album_parent() -> Option<PathBuf> {
    let roots = roots();
    let home = glib::home_dir();
    if roots.contains(&home) {
        return glib::user_special_dir(glib::UserDirectory::Pictures).filter(|dir| dir.is_dir());
    }
    roots.into_iter().next()
}

/// Where files made from the one at `path` are saved: beside it, or in
/// Pictures for a cloud photo, whose folder only holds downloads
pub fn save_dir(path: &Path) -> PathBuf {
    if crate::cloud::is_remote(path) {
        return glib::user_special_dir(glib::UserDirectory::Pictures).unwrap_or_else(glib::home_dir);
    }
    path.parent().map(Path::to_path_buf).unwrap_or_default()
}

/// Albums: the folders right inside the library folders, empty ones too;
/// with the home folder as the library, the folders inside Pictures and
/// the home folders that hold photos or videos
pub fn albums() -> Vec<PathBuf> {
    let screenshots = screenshots_dir();
    let home = glib::home_dir();
    let mut parents: Vec<PathBuf> = roots();
    if parents.contains(&home)
        && let Some(pictures) = glib::user_special_dir(glib::UserDirectory::Pictures)
    {
        parents.push(pictures);
    }
    let mut albums: Vec<PathBuf> = parents
        .iter()
        .filter_map(|root| std::fs::read_dir(root).ok())
        .flat_map(|entries| entries.flatten())
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .filter(|entry| !hidden_on_windows(&entry.path(), &entry.file_name().to_string_lossy()))
        .map(|entry| entry.path())
        .filter(|path| Some(path) != screenshots.as_ref())
        // Books and audiobooks have pages of their own
        .filter(|path| {
            path.file_name().is_none_or(|name| {
                let name = name.to_string_lossy().to_lowercase();
                !BOOK_FOLDERS.contains(&name.as_str()) && !AUDIOBOOK_FOLDERS.contains(&name.as_str())
            })
        })
        // Home folders count only when they hold photos or videos
        .filter(|path| path.parent() != Some(home.as_path()) || holds_media(path))
        .filter(|path| !roots().contains(path))
        // Pictures holds the albums; it is not one itself
        .filter(|path| !parents.contains(path))
        .collect();
    albums.dedup();
    albums.sort_by_key(|path| path.file_name().map(|name| name.to_string_lossy().to_lowercase()));
    albums
}

/// Length of a video in seconds, and its width and height as shown
fn video_info(path: &Path) -> (Option<u32>, Option<(u32, u32)>) {
    crate::gst_ready();
    // One for the whole scan, as making it starts GStreamer's registry
    thread_local! {
        static DISCOVERER: Option<gst_pbutils::Discoverer> =
            gst_pbutils::Discoverer::new(gst::ClockTime::from_seconds(5)).ok();
    }
    let Some(info) = glib::filename_to_uri(path, None)
        .ok()
        .and_then(|uri| DISCOVERER.with(|discoverer| discoverer.as_ref()?.discover_uri(&uri).ok()))
    else {
        return (None, None);
    };
    let duration = info.duration().map(|duration| duration.seconds() as u32);
    let size = info.video_streams().first().map(|stream| {
        let (width, height) = (stream.width(), stream.height());
        // Phone videos filmed upright are kept sideways with a rotation tag
        use gst_pbutils::prelude::DiscovererStreamInfoExt;
        let turned = stream
            .tags()
            .and_then(|tags| tags.get::<gst::tags::ImageOrientation>())
            .is_some_and(|tag| matches!(tag.get(), "rotate-90" | "rotate-270" | "flip-rotate-90" | "flip-rotate-270"));
        if turned { (height, width) } else { (width, height) }
    });
    (duration, size.filter(|(width, height)| *width > 0 && *height > 0))
}

/// Images smaller than this are icons or parts of websites, not photos
const MIN_PHOTO_BYTES: u64 = 16 * 1024;

/// Whether an image of `size` is too small to be a photo
fn is_small(size: Option<(u32, u32)>) -> bool {
    SKIP_SMALL.load(std::sync::atomic::Ordering::Relaxed)
        && size.is_some_and(|(width, height)| width.max(height) < 400)
}

/// Whether icons and small images are left out, as set in Preferences;
/// read by the scan off the main thread
pub static SKIP_SMALL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Width and height of a PNG, from its header
fn png_size(path: &Path) -> Option<(u32, u32)> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut head = [0; 24];
    file.read_exact(&mut head).ok()?;
    if &head[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(head[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(head[20..24].try_into().ok()?);
    Some((width, height))
}

/// `utc` seconds as local time, as EXIF dates are
fn local_seconds(utc: i64) -> i64 {
    glib::DateTime::from_unix_local(utc)
        .map(|date| utc + date.utc_offset().as_seconds())
        .unwrap_or(utc)
}

/// When a JPEG photo was taken, where, and its size
#[allow(clippy::type_complexity)]
fn read_exif(path: &Path) -> (Option<i64>, Option<(f64, f64)>, Option<(u32, u32)>) {
    match jpeg_exif(path) {
        Some(found) => read_exif_block(found),
        None => (None, None, None),
    }
}

/// When a RAW photo was taken, where, and the size of its picture
#[allow(clippy::type_complexity)]
fn read_raw(path: &Path) -> (Option<i64>, Option<(f64, f64)>, Option<(u32, u32)>) {
    let picture = crate::raw::picture(path).and_then(|jpeg| jpeg_exif_of(&jpeg));
    let (taken, location, size) = picture.map_or((None, None, None), read_exif_block);
    if taken.is_some() && location.is_some() {
        return (taken, location, size);
    }
    // Most RAW files are TIFF files, which is what EXIF data is too, and
    // tell more than the picture inside
    let head = file_head(path, 2 << 20).filter(|head| head.starts_with(b"II*\0") || head.starts_with(b"MM\0*"));
    let own = head.map_or((None, None, None), |head| read_exif_block((Some(head), None)));
    (taken.or(own.0), location.or(own.1), size)
}

#[allow(clippy::type_complexity)]
fn read_exif_block(
    (exif, size): (Option<Vec<u8>>, Option<(u32, u32)>),
) -> (Option<i64>, Option<(f64, f64)>, Option<(u32, u32)>) {
    let Some(exif) = exif else {
        return (None, None, size);
    };
    let mut metadata = gufo::Metadata::new();
    if metadata.add_raw_exif(exif).is_err() {
        return (None, None, size);
    }
    // The size as shown: a photo kept turned on its side is taller than wide
    use gufo::common::orientation::Rotation;
    let turned = metadata
        .orientation()
        .is_some_and(|orientation| matches!(orientation.rotate(), Rotation::_90 | Rotation::_270));
    let size = size.map(|(width, height)| if turned { (height, width) } else { (width, height) });
    let taken = metadata.date_time_original().map(|date| match date {
        gufo::common::datetime::DateTime::Naive(naive) => naive.and_utc().timestamp(),
        gufo::common::datetime::DateTime::FixedOffset(fixed) => fixed.naive_local().and_utc().timestamp(),
    });
    let location = metadata
        .gps_location()
        .map(|location| (location.lat.0, location.lon.0))
        .filter(|(lat, lon)| lat.is_finite() && lon.is_finite() && (*lat != 0. || *lon != 0.));
    (taken, location, size)
}

/// The EXIF block of a JPEG file and its size, read from its first segments
#[allow(clippy::type_complexity)]
pub fn jpeg_exif(path: &Path) -> Option<(Option<Vec<u8>>, Option<(u32, u32)>)> {
    jpeg_exif_of(&file_head(path, 256 * 1024)?)
}

/// The first `length` bytes of the file at `path`, or all it has
fn file_head(path: &Path, length: u64) -> Option<Vec<u8>> {
    let mut head = Vec::new();
    std::fs::File::open(path).ok()?.take(length).read_to_end(&mut head).ok()?;
    Some(head)
}

/// As [`jpeg_exif`], of the start of a JPEG file in memory
#[allow(clippy::type_complexity)]
pub fn jpeg_exif_of(head: &[u8]) -> Option<(Option<Vec<u8>>, Option<(u32, u32)>)> {
    if head.get(..2)? != [0xff, 0xd8] {
        return None;
    }
    let mut exif = None;
    let mut pos = 2;
    while pos + 4 <= head.len() {
        if head[pos] != 0xff {
            break;
        }
        let marker = head[pos + 1];
        let length = u16::from_be_bytes([head[pos + 2], head[pos + 3]]) as usize;
        let Some(data) = head.get(pos + 4..pos + 2 + length) else {
            break;
        };
        if marker == 0xe1 && data.starts_with(b"Exif\0\0") && exif.is_none() {
            exif = Some(data[6..].to_vec());
        }
        // Start of frame: the size, and the picture data follows
        if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) && data.len() >= 5 {
            let height = u16::from_be_bytes([data[1], data[2]]) as u32;
            let width = u16::from_be_bytes([data[3], data[4]]) as u32;
            return Some((exif, Some((width, height))));
        }
        if marker == 0xda {
            break;
        }
        pos += 2 + length;
    }
    Some((exif, None))
}

/// Cover photos chosen for albums
pub fn covers() -> HashMap<PathBuf, PathBuf> {
    std::fs::read_to_string(marked_path("covers"))
        .map(|text| {
            text.lines()
                .filter_map(|line| line.split_once('\t'))
                .map(|(album, photo)| (PathBuf::from(album), PathBuf::from(photo)))
                .collect()
        })
        .unwrap_or_default()
}

pub fn save_covers(covers: &HashMap<PathBuf, PathBuf>) {
    let text: String = covers
        .iter()
        .filter_map(|(album, photo)| Some(format!("{}\t{}\n", album.to_str()?, photo.to_str()?)))
        .collect();
    let path = marked_path("covers");
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, text);
}

/// Whether `path` is a photo or video Blick shows
pub fn is_media(path: &Path) -> bool {
    let extension = path
        .extension()
        .map(|x| x.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    IMAGE_EXTENSIONS.contains(&extension.as_str())
        || VIDEO_EXTENSIONS.contains(&extension.as_str())
        || crate::raw::is_raw(path)
}

/// A photo or video in the trash, and where it was before
#[derive(Debug, Clone)]
pub struct Trashed {
    pub item: Item,
    pub original: PathBuf,
    pub info: PathBuf,
}

/// Photos and videos in the home trash, newest deleted first
pub fn trashed() -> Vec<Trashed> {
    let trash = glib::user_data_dir().join("Trash");
    let Ok(entries) = std::fs::read_dir(trash.join("info")) else {
        return Vec::new();
    };
    let mut list: Vec<Trashed> = entries
        .flatten()
        .filter_map(|entry| {
            let info = entry.path();
            let name = info.file_stem()?.to_os_string();
            let file = trash.join("files").join(&name);
            if !is_media(&file) || !file.is_file() {
                return None;
            }
            let text = std::fs::read_to_string(&info).ok()?;
            let original = text.lines().find_map(|line| line.strip_prefix("Path="))?;
            let original = PathBuf::from(glib::Uri::unescape_string(original, None::<&str>)?.as_str());
            let deleted = text
                .lines()
                .find_map(|line| line.strip_prefix("DeletionDate="))
                .and_then(|date| chrono::NaiveDateTime::parse_from_str(date, "%Y-%m-%dT%H:%M:%S").ok())
                .map_or(0, |date| date.and_utc().timestamp());
            let video = VIDEO_EXTENSIONS.contains(
                &file.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default().as_str(),
            );
            Some(Trashed {
                item: Item {
                    path: file,
                    date: deleted,
                    video,
                    location: None,
                    modified: deleted,
                    size: None,
                    duration: None,
                    live: false,
                },
                original,
                info,
            })
        })
        .collect();
    list.sort_by_key(|trashed| std::cmp::Reverse(trashed.item.date));
    list
}

/// Whether the photo at `path` carries a short video, as Google's and
/// Samsung's motion photos do
pub fn is_motion_photo(path: &Path) -> bool {
    if live_photo_video(path).is_some() {
        return true;
    }
    let extension = path
        .extension()
        .map(|x| x.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if !matches!(extension.as_str(), "jpg" | "jpeg") {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = vec![0; 128 * 1024];
    let read = file.read(&mut head).unwrap_or(0);
    let head = &head[..read];
    [&b"MotionPhoto"[..], b"MicroVideo"]
        .iter()
        .any(|marker| head.windows(marker.len()).any(|window| window == *marker))
}

/// The video inside a motion photo, written to the cache
pub fn motion_video(path: &Path) -> Option<PathBuf> {
    if let Some(video) = live_photo_video(path) {
        return Some(video);
    }
    let bytes = std::fs::read(path).ok()?;
    // The MP4 follows the JPEG and starts with its "ftyp" box
    let start = bytes
        .windows(8)
        .enumerate()
        .skip(1024)
        .find(|(_, window)| &window[4..] == b"ftyp")
        .map(|(index, _)| index)?;
    let name = glib::compute_checksum_for_string(glib::ChecksumType::Md5, path.to_string_lossy().as_ref())?;
    let target = glib::user_cache_dir().join("blick").join("motion").join(format!("{name}.mp4"));
    std::fs::create_dir_all(target.parent()?).ok()?;
    std::fs::write(&target, &bytes[start..]).ok()?;
    Some(target)
}

/// The town a place belongs to, with its country, from GeoNames' towns of
/// more than 15 000 people: the largest within 25 km, so a district counts
/// as its city, else the nearest within 50 km, else within 150 km
pub fn place_name((lat, lon): (f64, f64)) -> Option<String> {
    static PLACES: std::sync::OnceLock<Vec<(String, f32, f32, u32)>> = std::sync::OnceLock::new();
    let places = PLACES.get_or_init(|| {
        let Ok(data) = gio::resources_lookup_data(
            "/io/github/Replexo/Blick/places.tsv",
            gio::ResourceLookupFlags::NONE,
        ) else {
            return Vec::new();
        };
        String::from_utf8_lossy(&data)
            .lines()
            .filter_map(|line| {
                let mut parts = line.split('\t');
                let name = parts.next()?;
                let country = parts.next()?;
                let lat = parts.next()?.parse().ok()?;
                let lon = parts.next()?.parse().ok()?;
                let people = parts.next()?.parse().ok()?;
                Some((format!("{name}, {country}"), lat, lon, people))
            })
            .collect()
    });
    let (lat, lon) = (lat as f32, lon as f32);
    let scale = lat.to_radians().cos();
    // Distances in km
    let near: Vec<(&String, f32, u32)> = places
        .iter()
        .filter(|(_, plat, _, _)| (plat - lat).abs() < 1.5)
        .map(|(name, plat, plon, people)| {
            let dx = (plon - lon) * scale;
            let dy = plat - lat;
            (name, (dx * dx + dy * dy).sqrt() * 111., *people)
        })
        .filter(|(_, km, _)| *km < 150.)
        .collect();
    // A village or an island far from any town goes with the nearest town
    // within 150 km rather than showing as numbers
    near.iter()
        .filter(|(_, km, _)| *km < 25.)
        .max_by_key(|(_, _, people)| *people)
        .or_else(|| near.iter().filter(|(_, km, _)| *km < 50.).min_by(|a, b| a.1.total_cmp(&b.1)))
        .or_else(|| near.iter().min_by(|a, b| a.1.total_cmp(&b.1)))
        .map(|(name, _, _)| (*name).clone())
}

/// The kinds of media the sidebar lists
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Panorama,
    /// 360° photos, to look around in
    Sphere,
    Animated,
    Raw,
    MotionPhoto,
}

/// A name from a file name: dots and underscores as spaces, cut before the
/// year or before tags like 1080p, and without leading or trailing marks
pub fn clean_title(name: &str) -> String {
    const TAGS: &[&str] = &[
        "2160p", "1080p", "720p", "480p", "4k", "uhd", "hdr", "bluray", "blu-ray", "brrip",
        "bdrip", "webrip", "web-dl", "webdl", "web", "hdtv", "dvdrip", "x264", "x265", "h264",
        "h265", "hevc", "aac", "ac3", "dts", "remux", "proper", "repack", "extended",
    ];
    let spaced = name.replace(['.', '_'], " ");
    let mut words = Vec::new();
    for (index, word) in spaced.split_whitespace().enumerate() {
        let bare = word.trim_matches(|c: char| "()[]{}".contains(c)).to_lowercase();
        let year = bare.len() == 4
            && (bare.starts_with("19") || bare.starts_with("20"))
            && bare.chars().all(|c| c.is_ascii_digit());
        // A year after the title ends it; a year alone may be the title
        if (year && index > 0) || TAGS.contains(&bare.as_str()) {
            break;
        }
        words.push(word);
    }
    words
        .join(" ")
        .trim_matches(|c: char| c == '-' || c == '(' || c == '[' || c.is_whitespace())
        .to_string()
}

/// `name` with each word capitalised, short joining words in lower case,
/// so "rick AND morty" and "Rick and Morty" are the same show
pub fn title_case(name: &str) -> String {
    const SMALL: &[&str] = &["a", "an", "and", "as", "at", "by", "for", "in", "of", "on", "or", "the", "to"];
    name.split_whitespace()
        .enumerate()
        .map(|(index, word)| {
            let lower = word.to_lowercase();
            if index > 0 && SMALL.contains(&lower.as_str()) {
                return lower;
            }
            // Keep words written in capitals, such as "USA" or "NCIS"
            if word.len() > 1 && word.chars().all(|c| !c.is_lowercase()) {
                return word.to_owned();
            }
            let mut chars = lower.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        })
        .collect::<Vec<String>>()
        .join(" ")
}

/// The year in a film's file name, as in "Title (2019).mkv"
pub fn movie_year(path: &Path) -> Option<u32> {
    let stem = path.file_stem()?.to_string_lossy().replace(['.', '_', '(', ')', '[', ']'], " ");
    stem.split_whitespace().skip(1).find_map(|word| {
        (word.len() == 4 && (word.starts_with("19") || word.starts_with("20")))
            .then(|| word.parse().ok())
            .flatten()
    })
}

/// A film's name from its file name, such as "Title" from
/// "Title.2019.1080p.mkv"
pub fn movie_title(path: &Path) -> String {
    let stem = path.file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
    let title = clean_title(&stem);
    if title.is_empty() { stem } else { title }
}

/// Picture files that may be the poster of a film, or of a show when `show`
/// is given: next to the video, as media centres save them, or in the show's
/// folder
pub fn poster_files(video: &Path, show: bool) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = video.parent() {
        dirs.push(dir.to_path_buf());
        // "Show/Season 1/…": the show's folder too
        if show
            && dir
                .file_name()
                .is_some_and(|name| name.to_string_lossy().to_lowercase().starts_with("season"))
            && let Some(parent) = dir.parent()
        {
            dirs.insert(0, parent.to_path_buf());
        }
    }
    let stem = video.file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
    let mut files = Vec::new();
    for dir in dirs {
        if !show {
            for name in [format!("{stem}-poster"), stem.clone()] {
                for extension in ["jpg", "jpeg", "png", "webp"] {
                    files.push(dir.join(format!("{name}.{extension}")));
                }
            }
        }
        for name in ["poster", "folder", "cover"] {
            for extension in ["jpg", "jpeg", "png", "webp"] {
                files.push(dir.join(format!("{name}.{extension}")));
            }
        }
    }
    files
}

/// The cover picture saved inside a video file, as MKV and MP4 files may
/// carry one
pub fn embedded_cover(video: &Path) -> Option<Vec<u8>> {
    crate::gst_ready();
    let discoverer = gst_pbutils::Discoverer::new(gst::ClockTime::from_seconds(5)).ok()?;
    let uri = glib::filename_to_uri(video, None).ok()?;
    let info = discoverer.discover_uri(&uri).ok()?;
    let tags = info.tags()?;
    let sample = tags
        .get::<gst::tags::Image>()
        .or_else(|| tags.get::<gst::tags::PreviewImage>())?;
    let sample = sample.get();
    let buffer = sample.buffer()?;
    let map = buffer.map_readable().ok()?;
    Some(map.as_slice().to_vec())
}

/// What a folder GNOME mounted from the network is of: its kind, its
/// details by name, and the path in it; none for a folder of this computer
fn mounted(path: &Path) -> Option<(String, HashMap<String, String>, PathBuf)> {
    let mut parts = path.iter();
    parts.find(|part| *part == "gvfs")?;
    let mount = parts.next()?.to_string_lossy().to_string();
    let (kind, details) = mount.split_once(':')?;
    let details = details
        .split(',')
        .filter_map(|detail| detail.split_once('='))
        .map(|(key, value)| {
            let value = glib::Uri::unescape_string(value, None).map_or_else(|| value.to_string(), |x| x.to_string());
            (key.to_string(), value)
        })
        .collect();
    Some((kind.to_string(), details, parts.collect()))
}

/// The name of a folder; of a whole share, as "photos" and not
/// "smb-share:server=nas,share=photos"
pub fn folder_name(path: &Path) -> String {
    if let Some((_, details, inside)) = mounted(path)
        && inside.as_os_str().is_empty()
        && let Some(name) = ["share", "server", "host"].iter().find_map(|key| details.get(*key))
    {
        return name.clone();
    }
    path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default()
}

/// The address of a folder on the network, as "smb://nas/photos"
pub fn network_address(path: &Path) -> Option<String> {
    let (kind, details, inside) = mounted(path)?;
    let kind = kind.strip_suffix("-share").unwrap_or(&kind);
    let mut address = format!("{kind}://{}", details.get("server").or(details.get("host"))?);
    if let Some(port) = details.get("port") {
        address.push_str(&format!(":{port}"));
    }
    if let Some(share) = details.get("share") {
        address.push_str(&format!("/{share}"));
    }
    if !inside.as_os_str().is_empty() {
        address.push_str(&format!("/{}", inside.display()));
    }
    Some(address)
}

/// Videos this long are films, not clips
pub const MOVIE_SECONDS: u32 = 40 * 60;

/// Whether `item` is a film: a long video that is not an episode
pub fn is_movie(item: &Item) -> bool {
    item.video
        // On Jellyfin short ones are films too
        && (item.duration.is_some_and(|seconds| seconds >= MOVIE_SECONDS) || crate::cloud::is_film(&item.path))
        && episode(&item.path).is_none()
}

/// An episode of a series: its show, season and number
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Episode {
    pub show: String,
    pub season: u32,
    pub number: u32,
    /// The episode's own name, when the file gives one
    pub title: String,
}

/// The episode a video file is, from names like "Show.Name.S01E02.mkv",
/// "Show Name 1x02.mp4" or "Show Name/Season 1/02.mkv"
pub fn episode(path: &Path) -> Option<Episode> {
    let extension = path.extension()?.to_str()?;
    if !VIDEO_EXTENSIONS.iter().any(|known| extension.eq_ignore_ascii_case(known)) {
        return None;
    }
    let stem = path.file_stem()?.to_string_lossy().to_string();
    let lower = stem.to_lowercase();
    let bytes = lower.as_bytes();
    let digits = |from: usize| -> (u32, usize) {
        let end = (from..bytes.len()).find(|&i| !bytes[i].is_ascii_digit()).unwrap_or(bytes.len());
        (lower[from..end].parse().unwrap_or(0), end)
    };
    // S01E02
    let mut found = None;
    let mut rest = 0;
    for i in 0..bytes.len().saturating_sub(3) {
        if bytes[i] == b's' && bytes[i + 1].is_ascii_digit() && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()) {
            let (season, end) = digits(i + 1);
            if end < bytes.len() && bytes[end] == b'e' && end + 1 < bytes.len() && bytes[end + 1].is_ascii_digit() {
                let (number, after) = digits(end + 1);
                found = Some((i, season, number));
                rest = after;
                break;
            }
        }
    }
    // 1x02
    if found.is_none() {
        for i in 1..bytes.len().saturating_sub(1) {
            if bytes[i] == b'x' && bytes[i - 1].is_ascii_digit() && bytes[i + 1].is_ascii_digit() {
                let start = (0..i).rev().find(|&j| !bytes[j].is_ascii_digit()).map_or(0, |j| j + 1);
                if i - start <= 2 && (start == 0 || !bytes[start - 1].is_ascii_alphanumeric()) {
                    let (season, _) = digits(start);
                    let (number, end) = digits(i + 1);
                    if end - i - 1 <= 3 {
                        found = Some((start, season, number));
                        rest = end;
                        break;
                    }
                }
            }
        }
    }
    let clean = |name: &str| -> String { clean_title(name) };
    let show_name = |name: &str| -> String { title_case(&clean_title(name)) };
    // "Show/Season 1/02 Title.mkv"
    let season_folder = path.parent().and_then(|dir| {
        let name = dir.file_name()?.to_string_lossy().to_lowercase();
        let number = name.strip_prefix("season")?.trim().parse::<u32>().ok()?;
        let show = dir.parent()?.file_name()?.to_string_lossy().to_string();
        Some((clean(&show), number))
    });
    match (found, season_folder) {
        (Some((start, season, number)), folder) => {
            let mut show = show_name(&stem[..start]);
            if show.is_empty() {
                show = folder.map(|(show, _)| title_case(&show))?;
            }
            let title = clean(stem.get(rest..).unwrap_or_default());
            Some(Episode { show, season, number, title })
        }
        (None, Some((show, season))) => {
            let show = title_case(&show);
            let (number, after) = digits(0);
            let title = clean(stem.get(after..).unwrap_or_default());
            (number > 0).then_some(Episode { show, season, number, title })
        }
        (None, None) => None,
    }
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Panorama, Kind::Sphere, Kind::Animated, Kind::Raw, Kind::MotionPhoto];
}

/// Whether the JPEG at `path` says it is a 360° photo, which cameras and
/// phones write in its XMP data
pub fn is_sphere(path: &Path) -> bool {
    file_head(path, 128 * 1024).is_some_and(|head| {
        let has = |text: &[u8]| head.windows(text.len()).any(|part| part == text);
        has(b"ProjectionType") && has(b"equirectangular")
    })
}

/// Whether `item` is of `kind`, from its name, folder and size
pub fn is_kind(item: &Item, kind: Kind) -> bool {
    let name = item
        .path
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let extension = item
        .path
        .extension()
        .map(|x| x.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match kind {
        Kind::Panorama => {
            !item.video
                && item.size.is_some_and(|(width, height)| height > 0 && width as f64 / height as f64 >= 2.)
        }
        Kind::Animated => extension == "gif",
        Kind::Raw => crate::raw::is_raw(&item.path),
        // Twice as wide as tall, all around and from floor to sky
        Kind::Sphere => {
            matches!(extension.as_str(), "jpg" | "jpeg")
                && item.size.is_some_and(|(width, height)| width >= 1000 && width.abs_diff(height * 2) <= 4)
                && is_sphere(&item.path)
        }
        // Google and Samsung name them so
        // or keep an iPhone Live Photo's video next to it
        Kind::MotionPhoto => {
            !item.video
                && (name.starts_with("mvimg_")
                    || name.contains(".mp.")
                    || name.ends_with("_mp.jpg")
                    || item.live)
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn parse(path: &str) -> Option<(String, u32, u32)> {
        episode(Path::new(path)).map(|e| (e.show, e.season, e.number))
    }

    #[test]
    fn app_folders_are_left_out() {
        for name in ["cache", "Cache", "metadata", "node_modules"] {
            assert!(skipped_folder(Path::new("/nowhere").join(name).as_path(), name), "{name}");
        }
        assert!(!skipped_folder(Path::new("/nowhere/Holidays"), "Holidays"));
    }

    #[test]
    fn network_folders_have_plain_names() {
        let share = Path::new("/run/user/1000/gvfs/smb-share:port=1445,server=nas,share=my%20photos");
        assert_eq!(folder_name(share), "my photos");
        assert_eq!(network_address(share).as_deref(), Some("smb://nas:1445/my photos"));
        assert_eq!(folder_name(&share.join("2024")), "2024");
        assert_eq!(network_address(&share.join("2024")).as_deref(), Some("smb://nas:1445/my photos/2024"));
        assert_eq!(folder_name(Path::new("/run/user/1000/gvfs/sftp:host=nas,user=me")), "nas");
        assert_eq!(folder_name(Path::new("/home/me/Pictures")), "Pictures");
        assert_eq!(network_address(Path::new("/home/me/Pictures")), None);
    }

    #[test]
    fn episodes_from_names() {
        assert_eq!(parse("/v/The.Office.S02E05.720p.mkv"), Some(("The Office".into(), 2, 5)));
        assert_eq!(parse("/v/Dark s1e10 - Alpha.mp4"), Some(("Dark".into(), 1, 10)));
        assert_eq!(parse("/v/Friends 3x07.avi"), Some(("Friends".into(), 3, 7)));
        assert_eq!(parse("/v/Lost/Season 2/04 Orientation.mkv"), Some(("Lost".into(), 2, 4)));
        assert_eq!(parse("/v/Lost/Season 2/S02E05.mkv"), Some(("Lost".into(), 2, 5)));
        assert_eq!(parse("/v/Holiday 2024.mp4"), None);
        assert_eq!(parse("/v/1920x1080 clip.mp4"), None);
        assert_eq!(parse("/v/The.Office.S02E05.jpg"), None);
    }
}
