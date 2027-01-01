// Copyright (c) 2026 Blick contributors
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Audiobooks: an M4B file with its chapters, or a folder of sound files
//! played one after another, and where each was left

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::comic::natural_cmp;
use crate::deps::*;
use crate::library::Item;

#[derive(Debug, Clone, PartialEq)]
pub struct Audiobook {
    /// The M4B file, or the folder of the tracks
    pub id: PathBuf,
    pub title: String,
    pub tracks: Vec<PathBuf>,
    /// Seconds each track takes, 0 when not known
    pub lengths: Vec<u32>,
}

impl Audiobook {
    pub fn length(&self) -> u32 {
        self.lengths.iter().sum()
    }

    /// Seconds from the start of the book to `seconds` into `track`
    pub fn elapsed(&self, track: usize, seconds: f64) -> f64 {
        self.lengths.iter().take(track).map(|length| f64::from(*length)).sum::<f64>() + seconds
    }
}

/// The audiobooks among `items`, by title
pub fn group(items: &[Item]) -> Vec<Audiobook> {
    let mut books: Vec<Audiobook> = Vec::new();
    let mut folders: HashMap<PathBuf, Vec<&Item>> = HashMap::new();
    for item in items {
        if item.path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("m4b")) {
            books.push(Audiobook {
                id: item.path.clone(),
                title: crate::comic::title(&item.path),
                tracks: vec![item.path.clone()],
                lengths: vec![item.duration.unwrap_or(0)],
            });
        } else if let Some(dir) = item.path.parent() {
            folders.entry(dir.to_path_buf()).or_default().push(item);
        }
    }
    for (dir, mut items) in folders {
        items.sort_by(|a, b| natural_cmp(&a.path.to_string_lossy(), &b.path.to_string_lossy()));
        let title = dir.file_name().map(|name| name.to_string_lossy().replace('_', " ")).unwrap_or_default();
        books.push(Audiobook {
            title,
            tracks: items.iter().map(|item| item.path.clone()).collect(),
            lengths: items.iter().map(|item| item.duration.unwrap_or(0)).collect(),
            id: dir,
        });
    }
    books.sort_by(|a, b| natural_cmp(&a.title, &b.title));
    books
}

/// A picture beside the sound file at `path`, or the one inside it
pub fn cover(path: &Path) -> Option<Vec<u8>> {
    if let Some(dir) = path.parent() {
        for name in ["cover.jpg", "cover.png", "folder.jpg", "Cover.jpg", "Folder.jpg"] {
            if let Ok(bytes) = std::fs::read(dir.join(name)) {
                return Some(bytes);
            }
        }
    }
    crate::library::embedded_cover(path)
}

// Chapters of M4B files

/// A box of an MP4 file: its kind and what is in it
fn boxes(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let size = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as usize;
        let kind = data.get(4..8)?;
        let (start, size) = match size {
            0 => (8, data.len()),
            1 => (16, usize::try_from(u64::from_be_bytes(data.get(8..16)?.try_into().ok()?)).ok()?),
            size => (8, size),
        };
        let inside = data.get(start..size)?;
        data = &data[size..];
        Some((kind, inside))
    })
}

fn inside<'a>(data: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    path.iter().try_fold(data, |data, kind| boxes(data).find(|(other, _)| other == *kind).map(|(_, inside)| inside))
}

fn number(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// The table of numbers after a box's version and count, `width` in a row
fn table(data: &[u8], start: usize, width: usize) -> Vec<Vec<u32>> {
    let count = number(data, start - 4).unwrap_or(0) as usize;
    (0..count)
        .map_while(|row| (0..width).map(|column| number(data, start + (row * width + column) * 4)).collect())
        .collect()
}

/// The part of the MP4 file that describes the rest
fn description(file: &mut std::fs::File) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let length = file.metadata().ok()?.len();
    let mut at = 0;
    while at + 8 <= length {
        let mut head = [0; 16];
        file.seek(SeekFrom::Start(at)).ok()?;
        file.read_exact(&mut head[..8]).ok()?;
        let mut size = u64::from(u32::from_be_bytes(head[..4].try_into().ok()?));
        let mut start = 8;
        if size == 1 {
            file.read_exact(&mut head[8..]).ok()?;
            size = u64::from_be_bytes(head[8..].try_into().ok()?);
            start = 16;
        } else if size == 0 {
            size = length - at;
        }
        if size < start {
            return None;
        }
        if &head[4..8] == b"moov" {
            // Never this large; a broken size is not read
            if size > 256 << 20 {
                return None;
            }
            let mut data = Vec::new();
            file.take(size - start).read_to_end(&mut data).ok()?;
            return Some(data);
        }
        at = at.checked_add(size)?;
    }
    None
}

/// The chapters inside the M4B file at `path`: where each starts, in
/// seconds, and its name; blocks
pub fn chapters(path: &Path) -> Vec<(f64, String)> {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let Some(movie) = description(&mut file) else {
        return Vec::new();
    };
    text_track(&movie, &mut file)
        .filter(|chapters| !chapters.is_empty())
        .or_else(|| inside(&movie, &[b"udta", b"chpl"]).map(chapter_list))
        .unwrap_or_default()
}

/// Nero's list: each a time in units of 100 nanoseconds and a short name
fn chapter_list(data: &[u8]) -> Vec<(f64, String)> {
    let mut chapters = Vec::new();
    let mut at = 9;
    while let (Some(time), Some(length)) = (data.get(at..at + 8), data.get(at + 8)) {
        let end = at + 9 + *length as usize;
        let Some(name) = data.get(at + 9..end) else { break };
        let time = u64::from_be_bytes(time.try_into().unwrap_or_default());
        chapters.push((time as f64 / 1e7, String::from_utf8_lossy(name).into_owned()));
        at = end;
    }
    chapters
}

/// Apple's way: a track of texts that the sound track names as its chapters
fn text_track(movie: &[u8], file: &mut std::fs::File) -> Option<Vec<(f64, String)>> {
    use std::io::{Read, Seek, SeekFrom};
    let tracks: Vec<&[u8]> = boxes(movie).filter(|(kind, _)| *kind == b"trak").map(|(_, track)| track).collect();
    let wanted = tracks.iter().find_map(|track| number(inside(track, &[b"tref", b"chap"])?, 0))?;
    let track = tracks.iter().find(|track| {
        inside(track, &[b"tkhd"]).and_then(|head| {
            number(head, if head.first() == Some(&1) { 20 } else { 12 })
        }) == Some(wanted)
    })?;
    let head = inside(track, &[b"mdia", b"mdhd"])?;
    let scale = f64::from(number(head, if head.first() == Some(&1) { 20 } else { 12 })?.max(1));
    let samples = inside(track, &[b"mdia", b"minf", b"stbl"])?;
    let part = |kind: &[u8; 4]| inside(samples, &[kind]);

    // How long each text is, in time and in bytes
    let times: Vec<u32> = table(part(b"stts")?, 8, 2)
        .iter()
        .flat_map(|row| std::iter::repeat_n(row[1], row[0].min(10_000) as usize))
        .collect();
    let sizes = part(b"stsz")?;
    let same = number(sizes, 4)?;
    let sizes: Vec<u32> = if same > 0 {
        vec![same; number(sizes, 8)?.min(10_000) as usize]
    } else {
        table(sizes, 12, 1).into_iter().map(|row| row[0]).collect()
    };
    // Where they are: chunks of so many samples each
    let chunks: Vec<u64> = match part(b"stco") {
        Some(offsets) => table(offsets, 8, 1).into_iter().map(|row| u64::from(row[0])).collect(),
        None => table(part(b"co64")?, 8, 2).into_iter().map(|row| u64::from(row[0]) << 32 | u64::from(row[1])).collect(),
    };
    let per_chunk = table(part(b"stsc")?, 8, 3);
    let mut chapters = Vec::new();
    let mut sample = 0;
    let mut time = 0.;
    for (index, start) in chunks.iter().enumerate() {
        let count = per_chunk.iter().rev().find(|row| row[0] as usize <= index + 1).map_or(1, |row| row[1]);
        let mut at = *start;
        for _ in 0..count {
            let Some(size) = sizes.get(sample).filter(|size| **size < 65_600) else {
                return Some(chapters);
            };
            let mut data = vec![0; *size as usize];
            file.seek(SeekFrom::Start(at)).ok()?;
            file.read_exact(&mut data).ok()?;
            let length = u16::from_be_bytes(data.get(..2)?.try_into().ok()?) as usize;
            let name = data.get(2..2 + length).map(|name| String::from_utf8_lossy(name).into_owned());
            chapters.push((time, name.unwrap_or_default()));
            time += f64::from(times.get(sample).copied().unwrap_or(0)) / scale;
            at += u64::from(*size);
            sample += 1;
        }
    }
    Some(chapters)
}

// Where each was left

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Place {
    pub track: usize,
    pub seconds: f64,
    pub finished: bool,
    /// When it was last listened to, in seconds since 1970
    pub at: i64,
}

fn places_path() -> PathBuf {
    glib::user_data_dir().join("blick").join("audiobooks.tsv")
}

pub fn places() -> HashMap<PathBuf, Place> {
    std::fs::read_to_string(places_path())
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            Some((
                PathBuf::from(parts.next()?),
                Place {
                    track: parts.next()?.parse().ok()?,
                    seconds: parts.next()?.parse().ok()?,
                    finished: parts.next()? == "1",
                    at: parts.next()?.parse().ok()?,
                },
            ))
        })
        .collect()
}

pub fn save_place(id: &Path, place: Place) {
    let mut all = places();
    all.insert(id.to_path_buf(), Place { at: glib::real_time() / 1_000_000, ..place });
    let mut text = String::new();
    for (id, place) in &all {
        let Some(id) = id.to_str().filter(|id| !id.contains(['\t', '\n'])) else { continue };
        text.push_str(&format!(
            "{id}\t{}\t{}\t{}\t{}\n",
            place.track,
            place.seconds,
            u8::from(place.finished),
            place.at
        ));
    }
    let file = places_path();
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Whole or not at all
    let temp = file.with_extension("tsv.new");
    if std::fs::write(&temp, text).is_ok() {
        let _ = std::fs::rename(&temp, &file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(path: &str, seconds: u32) -> Item {
        Item {
            path: path.into(),
            date: 0,
            video: false,
            location: None,
            modified: 0,
            size: None,
            duration: Some(seconds),
            live: false,
        }
    }

    #[test]
    fn reads_a_chapter_list() {
        let mut data = vec![1, 0, 0, 0, 0, 0, 0, 0, 2];
        for (seconds, name) in [(0_u64, "One"), (90, "Zwölf")] {
            data.extend((seconds * 10_000_000).to_be_bytes());
            data.push(name.len() as u8);
            data.extend(name.as_bytes());
        }
        assert_eq!(chapter_list(&data), [(0., "One".to_string()), (90., "Zwölf".to_string())]);
        // Cut off, or with nonsense for sizes: no more than there is
        assert_eq!(chapter_list(&data[..data.len() - 1]).len(), 1);
        assert_eq!(boxes(&[0, 0, 0, 3, b'm', b'o', b'o', b'v']).count(), 0);
        assert_eq!(boxes(&[0, 0, 0, 200, b'm', b'o', b'o', b'v']).count(), 0);
    }

    #[test]
    fn folders_and_files() {
        let books = group(&[
            item("/a/Audiobooks/The_Sea/10.mp3", 30),
            item("/a/Audiobooks/The_Sea/2.mp3", 20),
            item("/a/Dune.m4b", 100),
        ]);
        assert_eq!(books.len(), 2);
        assert_eq!((books[0].title.as_str(), books[0].length()), ("Dune", 100));
        assert_eq!(books[1].title, "The Sea");
        assert_eq!(books[1].tracks[0], Path::new("/a/Audiobooks/The_Sea/2.mp3"));
        assert_eq!(books[1].elapsed(1, 5.), 25.);
    }
}
