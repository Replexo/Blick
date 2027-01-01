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

//! The text read in photos, kept on this computer so search finds it

use std::collections::HashMap;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crate::deps::*;

/// Characters kept of each photo's text
const MOST_TEXT: usize = 4000;

/// The text of each photo read, and the time of the file it was read from
pub type Texts = HashMap<PathBuf, (i64, String)>;

/// Private to the user, as the text may be as well
pub fn dir() -> PathBuf {
    glib::user_cache_dir().join("blick").join("photo-text")
}

fn file(append: bool) -> std::io::Result<std::fs::File> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(dir())?;
    let path = dir().join(if append { "index.tsv" } else { "index.tsv.new" });
    let mut options = std::fs::OpenOptions::new();
    options.create(true).write(true).append(append).truncate(!append);
    #[cfg(unix)]
    options.mode(0o600);
    options.open(path)
}

/// Lower case, on one line and not too long
pub fn clean(text: &str) -> String {
    let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
    words.join(" ").chars().take(MOST_TEXT).collect()
}

fn line(path: &Path, modified: i64, text: &str) -> Option<String> {
    let path = path.to_str().filter(|path| !path.contains(['\t', '\n']))?;
    Some(format!("{path}\t{modified}\t{text}\n"))
}

fn parse(line: &str) -> Option<(PathBuf, (i64, String))> {
    let mut parts = line.splitn(3, '\t');
    Some((parts.next()?.into(), (parts.next()?.parse().ok()?, parts.next()?.to_owned())))
}

pub fn load() -> Texts {
    std::fs::read_to_string(dir().join("index.tsv"))
        .unwrap_or_default()
        .lines()
        .filter_map(parse)
        .collect()
}

/// Adds one photo; the newest line of a photo counts
pub fn add(path: &Path, modified: i64, text: &str) {
    let Some(line) = line(path, modified, text) else {
        return;
    };
    if let Err(err) = file(true).and_then(|mut file| file.write_all(line.as_bytes())) {
        tracing::warn!("Could not keep the text of a photo: {err}");
    }
}

/// Writes all of `texts` anew, without the photos that are gone
pub fn save(texts: &Texts) {
    let text: String = texts.iter().filter_map(|(path, (modified, text))| line(path, *modified, text)).collect();
    let written = file(false)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .and_then(|()| std::fs::rename(dir().join("index.tsv.new"), dir().join("index.tsv")));
    if let Err(err) = written {
        tracing::warn!("Could not keep the text of photos: {err}");
    }
}

/// Forgets all text
pub fn clear() {
    let _ = std::fs::remove_dir_all(dir());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_on_one_line() {
        assert_eq!(clean(" Total\n\tDUE  12 € "), "total due 12 €");
        assert_eq!(clean(&"é ".repeat(5000)).chars().count(), MOST_TEXT);
        let text = line(Path::new("/a b.jpg"), 5, "total due").unwrap();
        assert_eq!(parse(text.trim_end()), Some(("/a b.jpg".into(), (5, "total due".into()))));
        // A photo without text counts as read
        let text = line(Path::new("/a.jpg"), 5, "").unwrap();
        assert_eq!(parse(text.trim_end_matches('\n')), Some(("/a.jpg".into(), (5, String::new()))));
        assert_eq!(line(Path::new("/a\tb.jpg"), 5, ""), None);
    }
}
