// Copyright (c) 2026 Blick contributors
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Comics and manga: archives of pages (CBZ, CBR, CB7, CBT), read with
//! libarchive, and where each was left

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};

use crate::deps::*;

/// Comic book archives: ZIP, RAR, 7-Zip and TAR
pub const EXTENSIONS: &[&str] = &["cbz", "cbr", "cb7", "cbt"];

const PAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "avif", "jxl", "bmp", "tif", "tiff"];

/// Whether `path` is a comic book archive
pub fn is_comic(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| EXTENSIONS.contains(&ext.to_string_lossy().to_lowercase().as_str()))
}

/// Whether the archive entry `name` is a page, not macOS's extra files or
/// a hidden one
fn is_page(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name);
    !name.starts_with("__MACOSX")
        && !base.starts_with('.')
        && base
            .rsplit_once('.')
            .is_some_and(|(_, ext)| PAGE_EXTENSIONS.contains(&ext.to_lowercase().as_str()))
}

/// Orders names as people count: "page 2" before "page 10"
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let number = |chars: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut digits = String::new();
                    while let Some(c) = chars.peek().copied().filter(char::is_ascii_digit) {
                        digits.push(c);
                        chars.next();
                    }
                    let trimmed = digits.trim_start_matches('0').to_string();
                    (trimmed.len(), trimmed)
                };
                let order = number(&mut a).cmp(&number(&mut b));
                if order.is_ne() {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order.is_ne() {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// An entry's name: UTF-8, or else one character for each byte, so archives
/// made on Japanese or older systems open and each name stays its own
fn entry_name(bytes: &[u8]) -> compress_tools::Result<String> {
    Ok(match std::str::from_utf8(bytes) {
        Ok(name) => name.to_string(),
        Err(_) => bytes.iter().map(|byte| char::from(*byte)).collect(),
    })
}

/// The pages of the comic at `path`, in reading order
pub fn pages(path: &Path) -> Result<Vec<String>, String> {
    let file = File::open(path).map_err(|err| err.to_string())?;
    let mut names = match compress_tools::list_archive_files_with_encoding(file, entry_name) {
        Ok(names) => names,
        // Damaged or cut off: the pages up to there
        Err(_) => names_until_damage(path).filter(|names| !names.is_empty()).ok_or("Could not open the comic")?,
    };
    names.retain(|name| is_page(name));
    names.sort_by(|a, b| natural_cmp(a, b));
    if names.is_empty() {
        return Err("This comic has no pages".into());
    }
    Ok(names)
}

/// The entries of a damaged archive that can still be read
fn names_until_damage(path: &Path) -> Option<Vec<String>> {
    use compress_tools::{ArchiveContents, ArchiveIteratorBuilder};
    let file = File::open(path).ok()?;
    let mut names = Vec::new();
    for content in ArchiveIteratorBuilder::new(file).decoder(entry_name).build().ok()? {
        match content {
            ArchiveContents::StartOfEntry(name, _) => names.push(name),
            ArchiveContents::Err(_) => break,
            _ => {}
        }
    }
    Some(names)
}

/// One file of the archive at `path`
fn read_entry(path: &Path, name: &str) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    let mut data = Vec::new();
    compress_tools::uncompress_archive_file_with_encoding(file, &mut data, name, entry_name).ok()?;
    Some(data)
}

/// The first page, for the cover
pub fn cover(path: &Path) -> Option<Vec<u8>> {
    let first = pages(path).ok()?.into_iter().next()?;
    read_entry(path, &first)
}

/// What ComicInfo.xml, the file comic tools put in the archive, says
#[derive(Debug, Default, Clone)]
pub struct Info {
    /// Read from right to left
    pub manga: bool,
    pub writer: Option<String>,
    pub summary: Option<String>,
    pub genres: Vec<String>,
}

/// The comic's ComicInfo.xml, when it has one
pub fn info(path: &Path) -> Info {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(_) => return Info::default(),
    };
    let Some(name) = compress_tools::list_archive_files_with_encoding(file, entry_name)
        .ok()
        .and_then(|names| names.into_iter().find(|name| name.to_lowercase().ends_with("comicinfo.xml")))
    else {
        return Info::default();
    };
    let Some(xml) = read_entry(path, &name).map(|data| String::from_utf8_lossy(&data).into_owned()) else {
        return Info::default();
    };
    parse_info(&xml)
}

fn parse_info(xml: &str) -> Info {
    let field = |tag: &str| {
        let start = xml.find(&format!("<{tag}>"))? + tag.len() + 2;
        let end = start + xml[start..].find(&format!("</{tag}>"))?;
        let text = unescape(xml[start..end].trim());
        let text = text.trim().to_string();
        (!text.is_empty()).then_some(text)
    };
    Info {
        manga: field("Manga").is_some_and(|manga| manga == "YesAndRightToLeft"),
        writer: field("Writer"),
        summary: field("Summary"),
        genres: field("Genre")
            .map(|genres| genres.split(',').map(|genre| genre.trim().to_string()).filter(|g| !g.is_empty()).collect())
            .unwrap_or_default(),
    }
}

/// The text of an XML element: its entities, also numbered ones, as the
/// characters they stand for
pub fn unescape(text: &str) -> String {
    if let Some(plain) = text.strip_prefix("<![CDATA[").and_then(|text| text.strip_suffix("]]>")) {
        return plain.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let entity = rest.find(';').filter(|end| *end <= 10).and_then(|end| {
            let c = match &rest[1..end] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                name => {
                    let number = name.strip_prefix('#')?;
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => number.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, end + 1))
        });
        let (c, length) = entity.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[length..];
    }
    out.push_str(rest);
    out
}

/// A name from the file name: "One_Piece_v01.cbz" is "One Piece v01"
pub fn title(path: &Path) -> String {
    let stem = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
    let spaced = stem.replace('_', " ");
    let clean = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() { stem } else { clean }
}

/// Books that belong together, in reading order, or one on its own
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    /// The same between runs: the folder, or a name in it
    pub id: PathBuf,
    pub name: String,
    pub books: Vec<PathBuf>,
}

/// Words before a book's number that are not part of the series' name
const NUMBER_WORDS: &[&str] = &[
    "v", "vol", "volume", "c", "ch", "chap", "chapter", "ep", "episode", "issue", "no", "nr", "book", "part", "t",
    "tome", "band", "kapitel",
];

/// The part of a book's `title` before its number: "Moon Garden" of "Moon
/// Garden v01", nothing of "Chapter 3", and `None` without a number
fn series_part(title: &str) -> Option<&str> {
    // A number the title starts with is part of the name, as in "100
    // Bullets 2", unless it is the only one, as in "03 The Door"
    let digit = |c: char| c.is_ascii_digit();
    let name_start = title.find(|c: char| !digit(c)).unwrap_or(title.len());
    let Some(number) = title[name_start..].find(digit).map(|at| at + name_start) else {
        return (name_start > 0).then_some("");
    };
    let mut part = &title[..number];
    loop {
        part = part.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '!' && c != '?');
        let word = part.rfind(|c: char| !c.is_alphanumeric()).map_or(part, |at| {
            &part[at + part[at..].chars().next().map_or(1, char::len_utf8)..]
        });
        if word.is_empty() || !NUMBER_WORDS.contains(&word.to_lowercase().as_str()) {
            return Some(part);
        }
        part = &part[..part.len() - word.len()];
    }
}

/// Names to look the comic called `title` up by: without what tools add in
/// brackets, then also without the number of the book
pub fn lookup_names(title: &str) -> Vec<String> {
    let mut plain = String::new();
    let mut depth = 0;
    for c in title.chars() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' if depth > 0 => depth -= 1,
            _ if depth == 0 => plain.push(c),
            _ => {}
        }
    }
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut names = vec![plain.clone()];
    names.extend(series_part(&plain).map(str::to_owned));
    names.retain(|name| !name.is_empty());
    names.dedup();
    names
}

/// `books` by series: the numbered ones of the same name in one folder. A
/// folder of different comics is not one series.
pub fn group(books: impl IntoIterator<Item = PathBuf>) -> Vec<Series> {
    let mut folders: Vec<(PathBuf, Vec<(PathBuf, String)>)> = Vec::new();
    let mut known: HashMap<PathBuf, usize> = HashMap::new();
    for book in books {
        let dir = book.parent().map(Path::to_path_buf).unwrap_or_default();
        let index = *known.entry(dir.clone()).or_insert_with(|| {
            folders.push((dir, Vec::new()));
            folders.len() - 1
        });
        let title = title(&book);
        folders[index].1.push((book, title));
    }
    let mut all = Vec::new();
    for (dir, mut books) in folders {
        books.sort_by(|a, b| natural_cmp(&a.1, &b.1).then_with(|| a.0.cmp(&b.0)));
        let folder = dir.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        // The numbered books first, by the name before the number
        let mut parts: Vec<(String, String, Vec<PathBuf>)> = Vec::new();
        let mut loose = Vec::new();
        for (book, title) in books {
            let Some(part) = series_part(&title) else {
                loose.push((book, title));
                continue;
            };
            let key = part.to_lowercase();
            match parts.iter_mut().find(|(other, ..)| *other == key) {
                Some((.., books)) => books.push(book),
                None => parts.push((key, part.to_string(), vec![book])),
            }
        }
        // One without a number, such as an extra, joins the series it is
        // named after, or the only one in a folder of numbered chapters
        let chapters = matches!(parts.as_slice(), [(key, ..)] if key.is_empty());
        for (book, title) in loose {
            let lower = title.to_lowercase();
            let home = parts
                .iter_mut()
                .filter(|(key, ..)| {
                    chapters
                        || lower.strip_prefix(key.as_str()).is_some_and(|rest| !rest.starts_with(char::is_alphanumeric))
                })
                .max_by_key(|(key, ..)| key.len());
            match home {
                Some((.., books)) => books.push(book),
                None => all.push(Series { id: book.clone(), name: title, books: vec![book] }),
            }
        }
        for (key, part, books) in parts {
            if let [book] = books.as_slice() {
                all.push(Series { id: book.clone(), name: title(book), books });
                continue;
            }
            // The folder's name when it is the series', as it is written best
            let name = if key.is_empty() || folder.to_lowercase().contains(&key) { folder.clone() } else { part };
            let id = if key.is_empty() { dir.clone() } else { dir.join(&key) };
            all.push(Series { id, name, books });
        }
    }
    all
}

/// Where the pages of the comic being read are unpacked; only one comic's
pub fn pages_dir() -> PathBuf {
    glib::user_cache_dir().join("blick").join("comic-pages")
}

/// Unpacks the pages of `path` into `dir` as 0.jpg, 1.png, …, in reading
/// order, and calls `done` with each page's number once it is written.
/// Runs on a thread; stops when `done` returns false.
pub fn unpack(
    path: &Path,
    names: &[String],
    dir: &Path,
    alive: impl Fn() -> bool,
    done: impl Fn(usize, PathBuf) -> bool,
) -> Result<(), String> {
    use compress_tools::{ArchiveContents, ArchiveIteratorBuilder};
    use std::io::Write;

    std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    let index: HashMap<&str, usize> = names.iter().enumerate().map(|(i, name)| (name.as_str(), i)).collect();
    let file = File::open(path).map_err(|err| err.to_string())?;
    let iterator = ArchiveIteratorBuilder::new(file)
        .decoder(entry_name)
        .filter(|name, _| is_page(name))
        .build()
        .map_err(|_| "Could not open the comic".to_string())?;
    let mut current: Option<(usize, PathBuf, File)> = None;
    for content in iterator {
        match content {
            ArchiveContents::StartOfEntry(name, _) => {
                if !alive() {
                    return Ok(());
                }
                current = index.get(name.as_str()).and_then(|number| {
                    let ext = name.rsplit_once('.').map(|(_, ext)| ext.to_lowercase()).unwrap_or_default();
                    let target = dir.join(format!("{number}.{ext}"));
                    File::create(&target).ok().map(|file| (*number, target, file))
                });
            }
            ArchiveContents::DataChunk(data) => {
                if let Some((_, _, file)) = current.as_mut() {
                    file.write_all(&data).map_err(|err| err.to_string())?;
                }
            }
            ArchiveContents::EndOfEntry => {
                if let Some((number, target, file)) = current.take() {
                    drop(file);
                    if !done(number, target) {
                        return Ok(());
                    }
                }
            }
            ArchiveContents::Err(_) => return Err("Part of the comic could not be read".into()),
        }
    }
    Ok(())
}

// Where each comic was left

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    #[default]
    Single,
    /// Two pages side by side, the cover alone
    Double,
    /// All pages one under another, as webtoons are read
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Progress {
    /// The page shown, from 0
    pub page: usize,
    pub pages: usize,
    pub right_to_left: bool,
    pub layout: Layout,
    pub fit_width: bool,
    /// When it was last read, in seconds since 1970; 0 if never
    pub read_at: i64,
    /// Read to the end once, or marked so; stays when it is read again
    pub read: bool,
}

impl Progress {
    pub fn finished(&self) -> bool {
        self.read
    }

    /// Begun and not read to the end yet
    pub fn begun(&self) -> bool {
        self.page > 0 && !self.read
    }

    /// Opened before, and not only marked as read
    pub fn opened(&self) -> bool {
        self.pages > 0
    }

    /// Whether its last page shows
    pub fn at_end(&self) -> bool {
        self.pages > 0 && self.page + 1 >= self.pages
    }
}

fn progress_path() -> PathBuf {
    glib::user_data_dir().join("blick").join("comics.tsv")
}

/// Where each comic was left, by its path
pub fn progress() -> HashMap<PathBuf, Progress> {
    let text = std::fs::read_to_string(progress_path()).unwrap_or_default();
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let path = PathBuf::from(parts.next()?);
            let mut number = || parts.next().and_then(|part| part.parse::<usize>().ok());
            let page = number()?;
            let pages = number()?;
            let right_to_left = number()? == 1;
            let layout = match number()? {
                1 => Layout::Double,
                2 => Layout::Vertical,
                _ => Layout::Single,
            };
            let fit_width = number().unwrap_or(0) == 1;
            let read_at = parts.next().and_then(|part| part.parse::<i64>().ok()).unwrap_or(0);
            let read = parts.next().map(|part| part == "1");
            let mut progress = Progress { page, pages, right_to_left, layout, fit_width, read_at, read: false };
            // Kept by an older version: read when it was left at its end
            progress.read = read.unwrap_or_else(|| progress.at_end());
            Some((path, progress))
        })
        .collect()
}

/// Keeps where `path` was left
pub fn save_progress(path: &Path, progress: Progress) {
    let mut all = self::progress();
    let read = progress.read || progress.at_end();
    let progress = Progress { read_at: glib::real_time() / 1_000_000, read, ..progress };
    // Only when it moved, for the server it may be from
    if all.insert(path.to_path_buf(), progress).is_none_or(|old| (old.page, old.read) != (progress.page, read)) {
        crate::cloud::left_at(path, progress);
    }
    write_progress(&all);
}

/// Keeps where books were left on their server, as it said
pub fn take_over(books: Vec<(PathBuf, Progress)>) {
    let mut all = progress();
    all.extend(books);
    write_progress(&all);
}

/// Marks `books` as read, or as not read and back at their first page
pub fn mark(books: &[PathBuf], read: bool) {
    let mut all = progress();
    for book in books {
        if read {
            let progress = all.entry(book.clone()).or_default();
            progress.read = true;
            progress.page = 0;
            crate::cloud::left_at(book, *progress);
        } else if let Some(progress) = all.get_mut(book) {
            progress.read = false;
            progress.page = 0;
            crate::cloud::left_at(book, *progress);
        }
    }
    write_progress(&all);
}

fn write_progress(all: &HashMap<PathBuf, Progress>) {
    let mut text = String::new();
    for (path, p) in all {
        let Some(path) = path.to_str() else { continue };
        if path.contains(['\t', '\n']) {
            continue;
        }
        let layout = match p.layout {
            Layout::Single => 0,
            Layout::Double => 1,
            Layout::Vertical => 2,
        };
        text.push_str(&format!(
            "{path}\t{}\t{}\t{}\t{layout}\t{}\t{}\t{}\n",
            p.page,
            p.pages,
            u8::from(p.right_to_left),
            u8::from(p.fit_width),
            p.read_at,
            u8::from(p.read)
        ));
    }
    let file = progress_path();
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Whole or not at all, so a crash while writing loses nothing
    let temp = file.with_extension("tsv.new");
    if std::fs::write(&temp, text).is_ok() {
        let _ = std::fs::rename(&temp, &file);
    }
}

/// How a comic not opened before is read: like the last one read of its
/// `series`, else as its ComicInfo.xml says
pub fn first_progress(path: &Path, series: &[PathBuf], info: &Info) -> Progress {
    let all = progress();
    let sibling = series
        .iter()
        .filter(|other| other.as_path() != path)
        .filter_map(|other| all.get(other))
        .filter(|progress| progress.opened())
        .max_by_key(|progress| progress.read_at);
    match sibling {
        Some(sibling) => Progress { page: 0, pages: 0, read_at: 0, read: false, ..*sibling },
        None => Progress { right_to_left: info.manga, ..Progress::default() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_naturally() {
        let mut names = vec!["p10.jpg", "p2.jpg", "p1.jpg", "P03.jpg"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["p1.jpg", "p2.jpg", "P03.jpg", "p10.jpg"]);
    }

    #[test]
    fn reads_comic_info() {
        let info = parse_info(
            "<ComicInfo><Writer>A &amp;amp; B</Writer><Summary>One&#10;two &quot;three&quot; &#x2014; R&D</Summary>\
             <Genre>Action, , Drama </Genre><Manga>YesAndRightToLeft</Manga></ComicInfo>",
        );
        assert_eq!(info.writer.as_deref(), Some("A &amp; B"));
        assert_eq!(info.summary.as_deref(), Some("One\ntwo \"three\" — R&D"));
        assert_eq!(info.genres, ["Action", "Drama"]);
        assert!(info.manga);
        assert_eq!(parse_info("<Summary><![CDATA[a <b> & c]]></Summary>").summary.as_deref(), Some("a <b> & c"));
    }

    #[test]
    fn names_the_series() {
        assert_eq!(series_part("Moon Garden v01"), Some("Moon Garden"));
        assert_eq!(series_part("Sky Tower - Ep. 12"), Some("Sky Tower"));
        assert_eq!(series_part("Captain Orbit #3 (2019)"), Some("Captain Orbit"));
        assert_eq!(series_part("100 Bullets 02"), Some("100 Bullets"));
        assert_eq!(series_part("Vol. 3 Ch. 12"), Some(""));
        assert_eq!(series_part("03 The Door"), Some(""));
        assert_eq!(series_part("ワンピース 第3巻"), Some("ワンピース 第"));
        assert_eq!(series_part("Watchmen"), None);
    }

    #[test]
    fn groups_books() {
        let found = |paths: &[&str]| {
            let mut found: Vec<(String, usize)> = group(paths.iter().map(PathBuf::from))
                .into_iter()
                .map(|series| (series.name, series.books.len()))
                .collect();
            found.sort();
            found
        };
        // A folder of different comics
        assert_eq!(
            found(&["/c/Batman 1.cbz", "/c/Batman 2.cbz", "/c/Maus.cbz", "/c/Captain_Orbit_001.cbz"]),
            [("Batman".into(), 2), ("Captain Orbit 001".into(), 1), ("Maus".into(), 1)]
        );
        // A series in a folder of its own, with an extra
        assert_eq!(
            found(&["/c/Moon Garden (2020)/moon_garden_v01.cbz", "/c/Moon Garden (2020)/moon_garden_v02.cbz", "/c/Moon Garden (2020)/Moon Garden Extras.cbz"]),
            [("Moon Garden (2020)".into(), 3)]
        );
        // Chapters named by number only
        assert_eq!(found(&["/c/Tower/Chapter 1.cbz", "/c/Tower/Chapter 10.cbz"]), [("Tower".into(), 2)]);
        // The same name in two folders
        assert_eq!(found(&["/a/X 1.cbz", "/a/X 2.cbz", "/b/X 1.cbz", "/b/X 2.cbz"]).len(), 2);
    }

    #[test]
    fn pages_only() {
        assert!(is_page("ch1/001.JPG"));
        assert!(!is_page("__MACOSX/._001.jpg"));
        assert!(!is_page("ComicInfo.xml"));
        assert!(!is_page("ch1/.thumb.png"));
    }

    #[test]
    fn names_to_look_up() {
        assert_eq!(lookup_names("Blame! v01 (2016) [Digital]"), ["Blame! v01", "Blame!"]);
        assert_eq!(lookup_names("One Piece"), ["One Piece"]);
        assert_eq!(lookup_names("Area 51"), ["Area 51", "Area"]);
        assert_eq!(lookup_names("[Group]"), Vec::<String>::new());
    }
}
