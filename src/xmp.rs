// Copyright (c) 2026 Blick contributors
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Favourites as five stars in an XMP file beside the photo, which digiKam,
//! darktable, Lightroom and Immich read too. The photo itself is not touched.

use std::path::{Path, PathBuf};

/// "photo.jpg.xmp", as digiKam and darktable name it
pub fn sidecar(photo: &Path) -> PathBuf {
    let mut name = photo.as_os_str().to_owned();
    name.push(".xmp");
    name.into()
}

const EMPTY: &str = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="0"/>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>
"#;

/// Where the rating in `xmp` is written, as an attribute or an element
fn rating_range(xmp: &str) -> Option<std::ops::Range<usize>> {
    if let Some(at) = xmp.find("xmp:Rating=") {
        let start = at + "xmp:Rating=".len() + 1;
        let quote = xmp[start - 1..].chars().next().filter(|c| matches!(c, '"' | '\''))?;
        return Some(start..start + xmp[start..].find(quote)?);
    }
    let start = xmp.find("<xmp:Rating>")? + "<xmp:Rating>".len();
    Some(start..start + xmp[start..].find('<')?)
}

pub fn rating(xmp: &str) -> Option<i32> {
    xmp[rating_range(xmp)?].trim().parse::<f64>().ok().map(|rating| rating as i32)
}

/// `xmp` with another rating, and everything else as it was
fn with_rating(xmp: &str, rating: i32) -> Option<String> {
    if let Some(range) = rating_range(xmp) {
        return Some(format!("{}{rating}{}", &xmp[..range.start], &xmp[range.end..]));
    }
    let at = xmp.find("<rdf:Description")? + "<rdf:Description".len();
    let space = if xmp.contains("xmlns:xmp=") { "" } else { r#" xmlns:xmp="http://ns.adobe.com/xap/1.0/""# };
    Some(format!("{}{space} xmp:Rating=\"{rating}\"{}", &xmp[..at], &xmp[at..]))
}

/// Gives the photo five stars, or none; blocks
pub fn set_favorite(photo: &Path, favorite: bool) -> std::io::Result<()> {
    let path = sidecar(photo);
    let old = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        // There, but not readable: left alone
        Err(err) => return Err(err),
    };
    if old.is_none() && !favorite {
        return Ok(());
    }
    // Other stars than five are the user's own rating and stay
    if !favorite && old.as_deref().and_then(rating) != Some(5) {
        return Ok(());
    }
    let new = with_rating(old.as_deref().unwrap_or(EMPTY), if favorite { 5 } else { 0 })
        .ok_or_else(|| std::io::Error::other("not an XMP file"))?;
    let temp = path.with_extension("xmp.new");
    std::fs::write(&temp, new)?;
    std::fs::rename(temp, path)
}

/// Those of `photos` with five stars in an XMP file; blocks
pub fn favorites(photos: Vec<PathBuf>) -> Vec<PathBuf> {
    photos
        .into_iter()
        .filter(|photo| std::fs::read_to_string(sidecar(photo)).is_ok_and(|text| rating(&text) == Some(5)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_rest() {
        assert_eq!(rating(EMPTY), Some(0));
        assert_eq!(rating(&with_rating(EMPTY, 5).unwrap()), Some(5));
        let element = "<rdf:Description><xmp:Rating>3</xmp:Rating><dc:x>1</dc:x></rdf:Description>";
        assert_eq!(with_rating(element, 5).unwrap(), element.replace('3', "5"));
        let without = r#"<rdf:Description rdf:about="" a="1"/>"#;
        let new = with_rating(without, 5).unwrap();
        assert_eq!(rating(&new), Some(5));
        assert!(new.contains("xmlns:xmp=") && new.ends_with(r#"rdf:about="" a="1"/>"#));
        assert_eq!(with_rating("no", 5), None);
    }
}
