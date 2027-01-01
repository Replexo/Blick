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

//! Finding copies of photos

use super::*;

/// What was read of a file, good while its length and time stay the same
#[derive(Debug, Clone, Default, PartialEq)]
struct Seen {
    length: u64,
    modified: u128,
    checksum: Option<String>,
    print: Option<u64>,
}

/// The checksums and fingerprints from earlier searches, so each file is
/// read once
#[derive(Default)]
struct Known {
    seen: HashMap<PathBuf, Seen>,
    changed: bool,
}

impl Known {
    fn file() -> PathBuf {
        glib::user_cache_dir().join("blick").join("duplicates.tsv")
    }

    fn load() -> Self {
        let text = std::fs::read_to_string(Self::file()).unwrap_or_default();
        Self { seen: text.lines().filter_map(Self::parse).collect(), changed: false }
    }

    fn parse(line: &str) -> Option<(PathBuf, Seen)> {
        let mut parts = line.split('\t');
        let path = PathBuf::from(parts.next()?);
        let seen = Seen {
            length: parts.next()?.parse().ok()?,
            modified: parts.next()?.parse().ok()?,
            checksum: parts.next().filter(|text| !text.is_empty()).map(str::to_owned),
            print: parts.next().and_then(|text| u64::from_str_radix(text, 16).ok()),
        };
        Some((path, seen))
    }

    fn line(path: &Path, seen: &Seen) -> Option<String> {
        let path = path.to_str().filter(|path| !path.contains(['\t', '\n']))?;
        let print = seen.print.map(|print| format!("{print:x}")).unwrap_or_default();
        let checksum = seen.checksum.as_deref().unwrap_or_default();
        Some(format!("{path}\t{}\t{}\t{checksum}\t{print}\n", seen.length, seen.modified))
    }

    /// Kept only for the files still in the library
    fn save(&self, items: &[Item]) {
        let paths: HashSet<&Path> = items.iter().map(|item| item.path.as_path()).collect();
        if !self.changed && self.seen.keys().all(|path| paths.contains(path.as_path())) {
            return;
        }
        let text: String = self
            .seen
            .iter()
            .filter(|(path, _)| paths.contains(path.as_path()))
            .filter_map(|(path, seen)| Self::line(path, seen))
            .collect();
        let file = Self::file();
        let temp = file.with_extension("tsv.new");
        if let Err(err) = std::fs::write(&temp, text).and_then(|()| std::fs::rename(&temp, &file)) {
            tracing::warn!("Could not keep the search for duplicates: {err}");
        }
    }

    /// The entry of `path`, emptied when the file changed
    fn entry(&mut self, path: &Path) -> Option<&mut Seen> {
        let metadata = std::fs::metadata(path).ok()?;
        let length = metadata.len();
        let modified = metadata.modified().ok()?.duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_nanos());
        let seen = self.seen.entry(path.to_path_buf()).or_default();
        if seen.length != length || seen.modified != modified {
            *seen = Seen { length, modified, ..Default::default() };
        }
        Some(seen)
    }

    fn checksum(&mut self, path: &Path) -> Option<String> {
        let seen = self.entry(path)?;
        if seen.checksum.is_none() {
            seen.checksum = file_checksum(path);
            self.changed = true;
        }
        self.seen.get(path)?.checksum.clone()
    }

    fn print(&mut self, path: &Path) -> Option<u64> {
        let seen = self.entry(path)?;
        if seen.print.is_none() {
            seen.print = thumbnail_print(path);
            self.changed = true;
        }
        self.seen.get(path)?.print
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembered_lines() {
        let path = Path::new("/a/b c.jpg");
        let seen = Seen { length: 12, modified: 34, checksum: Some("ab".into()), print: Some(0xff) };
        let line = Known::line(path, &seen).unwrap();
        assert_eq!(Known::parse(line.trim_end_matches('\n')), Some((path.to_path_buf(), seen)));
        let seen = Seen { length: 1, modified: 2, checksum: None, print: None };
        let line = Known::line(path, &seen).unwrap();
        assert_eq!(Known::parse(line.trim_end_matches('\n')), Some((path.to_path_buf(), seen)));
        assert_eq!(Known::line(Path::new("/a\tb"), &seen_default()), None);
    }

    fn seen_default() -> Seen {
        Seen::default()
    }
}

/// Groups of copies: files with the same content, and photos whose
/// thumbnails look alike, taken within a day of each other
pub(super) fn find_duplicates(items: &[Item]) -> Vec<Vec<Item>> {
    let mut known = Known::load();
    let mut groups: Vec<Vec<Item>> = Vec::new();
    let mut grouped: HashSet<PathBuf> = HashSet::new();

    // Same content: same length first, then the same checksum
    let mut by_length: HashMap<u64, Vec<&Item>> = HashMap::new();
    for item in items {
        if let Ok(metadata) = std::fs::metadata(&item.path) {
            by_length.entry(metadata.len()).or_default().push(item);
        }
    }
    for same_length in by_length.values().filter(|list| list.len() > 1) {
        let mut by_sum: HashMap<String, Vec<Item>> = HashMap::new();
        for item in same_length {
            if let Some(sum) = known.checksum(&item.path) {
                by_sum.entry(sum).or_default().push((*item).clone());
            }
        }
        for group in by_sum.into_values().filter(|group| group.len() > 1) {
            grouped.extend(group.iter().map(|item| item.path.clone()));
            groups.push(group);
        }
    }

    // Look alike: a fingerprint of the thumbnail, compared with photos
    // taken around the same time
    let mut prints: Vec<(&Item, u64)> = items
        .iter()
        .filter(|item| !item.video && !grouped.contains(&item.path))
        .filter_map(|item| known.print(&item.path).map(|print| (item, print)))
        // Plain pictures, such as a sky, all have nearly the same print
        .filter(|(_, print)| (10..=54).contains(&print.count_ones()))
        .collect();
    prints.sort_by_key(|(item, _)| item.date);
    let mut used = vec![false; prints.len()];
    for i in 0..prints.len() {
        if used[i] {
            continue;
        }
        let mut group = vec![prints[i].0.clone()];
        for j in i + 1..prints.len() {
            if prints[j].0.date - prints[i].0.date > 24 * 60 * 60 {
                break;
            }
            if !used[j] && (prints[i].1 ^ prints[j].1).count_ones() <= 4 {
                used[j] = true;
                group.push(prints[j].0.clone());
            }
        }
        if group.len() > 1 {
            groups.push(group);
        }
    }
    known.save(items);
    groups.sort_by_key(|group| std::cmp::Reverse(group[0].date));
    groups
}

/// The copy to keep: the most pixels, then the largest file, then the
/// oldest, which is most likely the original
pub(super) fn best_copy(group: &[Item]) -> PathBuf {
    group
        .iter()
        .max_by_key(|item| {
            let pixels = item.size.map_or(0, |(w, h)| w as u64 * h as u64);
            let bytes = std::fs::metadata(&item.path).map_or(0, |m| m.len());
            (pixels, bytes, std::cmp::Reverse(item.modified))
        })
        .map(|item| item.path.clone())
        .unwrap_or_default()
}

/// Checksum of the file at `path`, read a piece at a time
pub(super) fn file_checksum(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let mut checksum = glib::Checksum::new(glib::ChecksumType::Md5)?;
    let mut buffer = vec![0; 1 << 20];
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        checksum.update(&buffer[..read]);
    }
    checksum.string().map(|x| x.to_string())
}

/// Difference hash of the cached thumbnail of `path`: 64 bits, one per
/// pair of neighbouring cells of a 9 × 8 grey grid
pub(super) fn thumbnail_print(path: &Path) -> Option<u64> {
    let uri = gio::File::for_path(path).uri().to_string();
    let cache = glib::user_cache_dir();
    let candidates = [
        cache_file(&cache.join("thumbnails").join("large"), &uri),
        cache_file(&cache.join("thumbnails").join("normal"), &uri),
        own_thumbnail(&uri, false),
        own_thumbnail(&uri, true),
    ];
    let texture = candidates
        .iter()
        .find_map(|candidate| gdk::Texture::from_filename(candidate).ok())?;
    let (width, height) = (texture.width() as usize, texture.height() as usize);
    if width < 9 || height < 8 {
        return None;
    }
    let stride = width * 4;
    let mut pixels = vec![0; stride * height];
    texture.download(&mut pixels, stride);
    let grey = |x: usize, y: usize| -> u32 {
        let px = x * width / 9;
        let py = y * height / 8;
        let i = py * stride + px * 4;
        pixels[i] as u32 * 3 + pixels[i + 1] as u32 * 6 + pixels[i + 2] as u32
    };
    let mut print = 0_u64;
    for y in 0..8 {
        for x in 0..8 {
            print = (print << 1) | u64::from(grey(x, y) > grey(x + 1, y));
        }
    }
    Some(print)
}
