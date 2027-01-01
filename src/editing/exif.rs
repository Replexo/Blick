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

//! Carries when and where a photo was taken over to its edited copy, as the
//! encoder writes only the picture

use std::path::Path;

/// `edited`, a JPEG, with the EXIF data of the JPEG at `original`
pub fn carry_over(original: &Path, edited: Vec<u8>) -> Vec<u8> {
    if !edited.starts_with(&[0xff, 0xd8]) {
        return edited;
    }
    let Some(exif) = crate::library::jpeg_exif(original).and_then(|(exif, _)| exif).and_then(upright) else {
        return edited;
    };
    insert(exif, edited)
}

fn insert(exif: Vec<u8>, jpeg: Vec<u8>) -> Vec<u8> {
    let Ok(length) = u16::try_from(exif.len() + 8) else {
        return jpeg;
    };
    // Behind the JFIF block, which comes first
    let mut at = 2;
    if jpeg.get(2..4) == Some(&[0xff, 0xe0]) && jpeg.len() > 6 {
        at = 4 + usize::from(u16::from_be_bytes([jpeg[4], jpeg[5]]));
    }
    if at > jpeg.len() {
        return jpeg;
    }
    let mut out = Vec::with_capacity(jpeg.len() + exif.len() + 10);
    out.extend_from_slice(&jpeg[..at]);
    out.extend_from_slice(&[0xff, 0xe1]);
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(b"Exif\0\0");
    out.extend_from_slice(&exif);
    out.extend_from_slice(&jpeg[at..]);
    out
}

/// `exif` for a photo saved upright, and without the small copy of the
/// photo inside, which shows it before the edit
fn upright(mut exif: Vec<u8>) -> Option<Vec<u8>> {
    let little = match exif.get(..4)? {
        [b'I', b'I', 42, 0] => true,
        [b'M', b'M', 0, 42] => false,
        _ => return None,
    };
    let number = |exif: &[u8], at: usize, size: usize| -> Option<usize> {
        let bytes = exif.get(at..at.checked_add(size)?)?;
        let add = |sum: usize, byte: &u8| sum << 8 | usize::from(*byte);
        Some(if little { bytes.iter().rev().fold(0, add) } else { bytes.iter().fold(0, add) })
    };
    let directory = number(&exif, 4, 4)?;
    let count = number(&exif, directory, 2)?;
    for n in 0..count {
        let entry = directory + 2 + n * 12;
        if number(&exif, entry, 2)? == 0x112 {
            let one = if little { [1, 0] } else { [0, 1] };
            exif.get_mut(entry + 8..entry + 10)?.copy_from_slice(&one);
        }
    }
    // The next directory holds the small copy: its bytes are blanked, as an
    // edit may hide something in the photo
    let next = directory + 2 + count * 12;
    let small = number(&exif, next, 4)?;
    if small != 0 {
        let entries = number(&exif, small, 2).unwrap_or(0);
        let value = |tag: usize| {
            (0..entries).map(|n| small + 2 + n * 12).find_map(|entry| {
                (number(&exif, entry, 2)? == tag).then(|| number(&exif, entry + 8, 4)).flatten()
            })
        };
        let place = value(0x201).zip(value(0x202));
        if let Some((start, length)) = place {
            exif.get_mut(start..start.checked_add(length)?)?.fill(0);
        }
        exif.get_mut(next..next + 4)?.fill(0);
    }
    Some(exif)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Turned by a quarter, with a small copy of four bytes
    fn sample() -> Vec<u8> {
        let mut exif = b"II*\0\x08\0\0\0".to_vec();
        exif.extend([1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 26, 0, 0, 0]);
        exif.extend([2, 0]);
        exif.extend([1, 2, 4, 0, 1, 0, 0, 0, 56, 0, 0, 0]);
        exif.extend([2, 2, 4, 0, 1, 0, 0, 0, 4, 0, 0, 0]);
        exif.extend([0, 0, 0, 0]);
        exif.extend([9, 9, 9, 9]);
        exif
    }

    #[test]
    fn upright_without_small_copy() {
        let exif = upright(sample()).unwrap();
        assert_eq!(exif.len(), sample().len());
        assert_eq!(exif[18], 1);
        assert_eq!(exif[22..26], [0; 4]);
        assert_eq!(exif[56..60], [0; 4]);
        // Cut off anywhere: refused, never a crash
        for end in 0..sample().len() {
            let _ = upright(sample()[..end].to_vec());
        }
        assert!(upright(b"nothing".to_vec()).is_none());
    }

    #[test]
    fn goes_behind_jfif() {
        let jpeg = vec![0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 1, 0xff, 0xdb];
        let out = insert(vec![7, 7], jpeg);
        assert_eq!(out[..8], [0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 1]);
        assert_eq!(out[8..], *b"\xff\xe1\0\x0aExif\0\0\x07\x07\xff\xdb");
    }
}
