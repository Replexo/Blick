// Copyright (c) 2026 Blick contributors
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! E-books: EPUB files taken apart into chapters of headings, paragraphs and
//! pictures. Their scripts, styles and links to the internet are left out,
//! so a book can neither run anything nor tell anyone it is read.

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};

use crate::comic::{Info, unescape};

/// Bytes read of one book at most, so a broken archive cannot fill the memory
const LIMIT: usize = 512 << 20;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub small: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    /// A heading, its level from 1
    Heading(u8, String),
    Paragraph {
        spans: Vec<Span>,
        /// How deep it is set in, as quotes and lists are
        indent: u8,
        centered: bool,
    },
    /// A picture, by its name in the book
    Image(String),
    Rule,
}

#[derive(Debug, Clone, Default)]
pub struct Chapter {
    /// From the table of contents; none when it goes on from the one before
    pub title: Option<String>,
    pub blocks: Vec<Block>,
    /// Characters, to tell how far through the book it is
    pub length: usize,
}

#[derive(Debug, Default)]
pub struct Book {
    pub title: Option<String>,
    pub chapters: Vec<Chapter>,
    pub images: HashMap<String, Vec<u8>>,
}

/// The name of an archive entry
fn entry_name(bytes: &[u8]) -> compress_tools::Result<String> {
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

/// The entries of the archive at `path` that `wanted` picks
fn entries(path: &Path, wanted: impl Fn(&str) -> bool + 'static) -> Result<HashMap<String, Vec<u8>>, String> {
    use compress_tools::{ArchiveContents, ArchiveIteratorBuilder};
    let file = File::open(path).map_err(|err| err.to_string())?;
    let iterator = ArchiveIteratorBuilder::new(file)
        .decoder(entry_name)
        .filter(move |name, _| wanted(name))
        .build()
        .map_err(|_| "Could not open the book".to_string())?;
    let mut found = HashMap::new();
    let mut current: Option<(String, Vec<u8>)> = None;
    let mut total = 0;
    for content in iterator {
        match content {
            ArchiveContents::StartOfEntry(name, _) => current = Some((name, Vec::new())),
            ArchiveContents::DataChunk(data) => {
                total += data.len();
                if total > LIMIT {
                    return Err("This book is too large".into());
                }
                if let Some((_, bytes)) = current.as_mut() {
                    bytes.extend_from_slice(&data);
                }
            }
            ArchiveContents::EndOfEntry => found.extend(current.take()),
            ArchiveContents::Err(_) => break,
        }
    }
    Ok(found)
}

// XML

/// A piece of XML or XHTML
#[derive(Debug, PartialEq)]
enum Token<'a> {
    /// Its name without prefix, its attributes, and whether it ends at once
    Open(&'a str, &'a str, bool),
    Close(&'a str),
    Text(&'a str),
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// `xml` in pieces; comments and declarations are left out
fn tokens(xml: &str) -> impl Iterator<Item = Token<'_>> {
    let mut rest = xml;
    std::iter::from_fn(move || {
        loop {
            if rest.is_empty() {
                return None;
            }
            if !rest.starts_with('<') {
                let end = rest.find('<').unwrap_or(rest.len());
                let (text, after) = rest.split_at(end);
                rest = after;
                return Some(Token::Text(text));
            }
            if rest.starts_with("<!--") {
                rest = rest.find("-->").map_or("", |end| &rest[end + 3..]);
                continue;
            }
            let end = tag_end(rest);
            let inside = rest[1..end].trim_end();
            rest = rest.get(end + 1..).unwrap_or_default();
            if inside.starts_with(['?', '!']) {
                continue;
            }
            if let Some(name) = inside.strip_prefix('/') {
                return Some(Token::Close(local(name.trim())));
            }
            let (inside, empty) = inside.strip_suffix('/').map_or((inside, false), |inside| (inside, true));
            let name_end = inside.find(char::is_whitespace).unwrap_or(inside.len());
            return Some(Token::Open(local(&inside[..name_end]), &inside[name_end..], empty));
        }
    })
}

/// Where the tag `text` starts with ends; a ">" in quotes is not its end
fn tag_end(text: &str) -> usize {
    let mut quote = None;
    for (at, c) in text.char_indices() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '>' => return at,
            None => {}
        }
    }
    text.len()
}

/// The attribute `name`, whatever its prefix
fn attribute(attributes: &str, name: &str) -> Option<String> {
    let mut rest = attributes;
    loop {
        let equals = rest.find('=')?;
        let key = local(rest[..equals].trim().rsplit(char::is_whitespace).next()?);
        let value = rest[equals + 1..].trim_start();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let end = value[1..].find(quote)? + 1;
        if key == name {
            return Some(unescape(&value[1..end]));
        }
        rest = &value[end + 1..];
    }
}

/// The names of entities in XHTML that XML does not know
fn entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = text.to_string();
    for (name, c) in [
        ("&nbsp;", "\u{a0}"),
        ("&mdash;", "—"),
        ("&ndash;", "–"),
        ("&hellip;", "…"),
        ("&lsquo;", "‘"),
        ("&rsquo;", "’"),
        ("&ldquo;", "“"),
        ("&rdquo;", "”"),
        ("&laquo;", "«"),
        ("&raquo;", "»"),
        ("&copy;", "©"),
        ("&shy;", "\u{ad}"),
        ("&eacute;", "é"),
        ("&egrave;", "è"),
        ("&agrave;", "à"),
        ("&uuml;", "ü"),
        ("&ouml;", "ö"),
        ("&auml;", "ä"),
        ("&szlig;", "ß"),
    ] {
        out = out.replace(name, c);
    }
    unescape(&out)
}

/// `href` as seen from the file `base`: a name in the archive, and the part
/// after "#"
fn resolve(base: &str, href: &str) -> (String, String) {
    let (href, anchor) = href.split_once('#').unwrap_or((href, ""));
    let href = gtk::glib::Uri::unescape_string(href, None::<&str>).map_or_else(|| href.to_string(), |x| x.to_string());
    if href.is_empty() {
        return (base.to_string(), anchor.to_string());
    }
    let mut parts: Vec<&str> = match href.starts_with('/') {
        true => Vec::new(),
        false => base.rsplit_once('/').map(|(dir, _)| dir.split('/').collect()).unwrap_or_default(),
    };
    for part in href.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    (parts.join("/"), anchor.to_string())
}

// The package

/// What the book's package file says
#[derive(Debug, Default)]
struct Package {
    title: Option<String>,
    info: Info,
    cover: Option<String>,
    /// Chapters in reading order
    spine: Vec<String>,
    /// The table of contents: EPUB 3's, or the NCX of EPUB 2
    toc: Option<String>,
}

fn package_name(path: &Path) -> Result<String, String> {
    let names = entries(path, |name| name == "META-INF/container.xml" || name == "META-INF/rights.xml")?;
    // Locked by a shop, for its own readers only
    if names.contains_key("META-INF/rights.xml") {
        return Err("This book is copy-protected and cannot be opened".into());
    }
    let container = names.get("META-INF/container.xml").ok_or("This is not an e-book")?;
    tokens(&String::from_utf8_lossy(container))
        .find_map(|token| match token {
            Token::Open("rootfile", attributes, _) => attribute(attributes, "full-path"),
            _ => None,
        })
        .ok_or_else(|| "This is not an e-book".to_string())
}

fn parse_package(xml: &str, base: &str) -> Package {
    let mut package = Package::default();
    // Files of the book by their id
    let mut files: HashMap<String, (String, String)> = HashMap::new();
    let mut cover_id = None;
    let mut order = Vec::new();
    let mut ncx = None;
    let mut writers: Vec<String> = Vec::new();
    let mut current = "";
    let mut text = String::new();
    for token in tokens(xml) {
        match token {
            Token::Open("item", attributes, _) => {
                let (Some(id), Some(href)) = (attribute(attributes, "id"), attribute(attributes, "href")) else {
                    continue;
                };
                let file = resolve(base, &href).0;
                let properties = attribute(attributes, "properties").unwrap_or_default();
                if properties.split(' ').any(|x| x == "cover-image") {
                    package.cover = Some(file.clone());
                }
                if properties.split(' ').any(|x| x == "nav") {
                    package.toc = Some(file.clone());
                }
                files.insert(id, (file, attribute(attributes, "media-type").unwrap_or_default()));
            }
            Token::Open("itemref", attributes, _) => {
                if attribute(attributes, "linear").as_deref() != Some("no") {
                    order.extend(attribute(attributes, "idref"));
                }
            }
            Token::Open("spine", attributes, _) => ncx = attribute(attributes, "toc"),
            Token::Open("meta", attributes, _) if attribute(attributes, "name").as_deref() == Some("cover") => {
                cover_id = attribute(attributes, "content");
            }
            Token::Open(name @ ("title" | "creator" | "description" | "subject"), _, false) => {
                current = name;
                text.clear();
            }
            Token::Text(part) if !current.is_empty() => text.push_str(part),
            Token::Close(name) if name == current => {
                let value = entities(&text).trim().to_string();
                if !value.is_empty() {
                    match current {
                        "title" if package.title.is_none() => package.title = Some(value),
                        "creator" => writers.push(value),
                        // Often HTML itself, written as text
                        "description" => package.info.summary = Some(plain_text(&value)),
                        "subject" => package.info.genres.extend(genre(&value).filter(|genre| !package.info.genres.contains(genre)).into_iter()),
                        _ => {}
                    }
                }
                current = "";
            }
            _ => {}
        }
    }
    package.info.writer = (!writers.is_empty()).then(|| writers.join(", "));
    package.info.genres.truncate(8);
    if package.cover.is_none() {
        package.cover = cover_id
            .and_then(|id| files.get(&id))
            .or_else(|| {
                files.iter().find(|(id, (_, kind))| id.to_lowercase().contains("cover") && kind.starts_with("image/")).map(|(_, file)| file)
            })
            .map(|(file, _)| file.clone());
    }
    if package.toc.is_none() {
        package.toc = ncx.and_then(|id| files.get(&id)).map(|(file, _)| file.clone());
    }
    package.spine = order.iter().filter_map(|id| files.get(id)).map(|(file, _)| file.clone()).collect();
    package
}

/// `html` without its tags
fn plain_text(html: &str) -> String {
    let mut out = String::new();
    for token in tokens(html) {
        match token {
            Token::Text(text) => out.push_str(&entities(text)),
            Token::Open("br" | "p" | "div", ..) if !out.is_empty() && !out.ends_with('\n') => out.push('\n'),
            _ => {}
        }
    }
    out.trim().to_string()
}

fn package(path: &Path) -> Result<Package, String> {
    let name = package_name(path)?;
    let wanted = name.clone();
    let files = entries(path, move |entry| entry == wanted)?;
    let xml = files.get(&name).ok_or("This is not an e-book")?;
    Ok(parse_package(&String::from_utf8_lossy(xml), &name))
}

/// The titles of a table of contents, with the file and anchor of each
fn parse_toc(xml: &str, base: &str) -> Vec<(String, String, String)> {
    let mut found = Vec::new();
    // EPUB 3 has several lists: contents, landmarks and printed pages
    let mut lists: Vec<bool> = Vec::new();
    let mut label = String::new();
    let mut inside = false;
    let mut link: Option<String> = None;
    for token in tokens(xml) {
        match token {
            Token::Open("nav", attributes, _) => {
                lists.push(attribute(attributes, "type").is_none_or(|kind| kind.split(' ').any(|x| x == "toc")));
            }
            Token::Close("nav") => {
                lists.pop();
            }
            Token::Open("a", attributes, _) if lists.last() == Some(&true) => {
                link = attribute(attributes, "href");
                inside = true;
                label.clear();
            }
            Token::Close("a") if inside => {
                inside = false;
                if let Some(href) = link.take() {
                    let (file, anchor) = resolve(base, &href);
                    found.push((clean(&label), file, anchor));
                }
            }
            // NCX: the label comes before the link
            Token::Open("navLabel", ..) => {
                inside = true;
                label.clear();
            }
            Token::Close("navLabel") => inside = false,
            Token::Open("content", attributes, _) => {
                if let Some(href) = attribute(attributes, "src") {
                    let (file, anchor) = resolve(base, &href);
                    found.push((clean(&label), file, anchor));
                }
            }
            Token::Text(text) if inside => label.push_str(&entities(text)),
            _ => {}
        }
    }
    found.retain(|(title, ..)| !title.is_empty());
    found
}

fn clean(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

// Chapters

/// Collects the text of one chapter
#[derive(Default)]
struct Writer {
    blocks: Vec<Block>,
    spans: Vec<Span>,
    heading: Option<u8>,
    bold: u8,
    italic: u8,
    small: u8,
    indent: u8,
    centered: bool,
    pre: bool,
    /// The number of the next entry of each open list; none for bullets
    lists: Vec<Option<usize>>,
}

impl Writer {
    fn text(&mut self, text: &str) {
        let text = entities(text);
        let mut clean = String::with_capacity(text.len());
        let mut space = self.spans.last().is_none_or(|span| span.text.ends_with([' ', '\n']));
        for c in text.chars() {
            if !self.pre && matches!(c, ' ' | '\n' | '\t' | '\r') {
                if !space {
                    clean.push(' ');
                }
                space = true;
            } else {
                clean.push(c);
                space = false;
            }
        }
        self.push(clean);
    }

    fn push(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        let span = Span { text, bold: self.bold > 0, italic: self.italic > 0, small: self.small > 0 };
        match self.spans.last_mut() {
            Some(last) if (last.bold, last.italic, last.small) == (span.bold, span.italic, span.small) => {
                last.text.push_str(&span.text);
            }
            _ => self.spans.push(span),
        }
    }

    /// Ends the paragraph or heading being written
    fn end(&mut self) {
        let mut spans = std::mem::take(&mut self.spans);
        if let Some(last) = spans.last_mut() {
            last.text.truncate(last.text.trim_end_matches([' ', '\n']).len());
        }
        if spans.iter().all(|span| span.text.trim().is_empty()) {
            return;
        }
        self.blocks.push(match self.heading {
            Some(level) => Block::Heading(level, clean(&spans.iter().map(|span| span.text.as_str()).collect::<String>())),
            None => Block::Paragraph { spans, indent: self.indent, centered: self.centered },
        });
    }
}

/// The blocks of the chapter `html`, a file called `name`, and the block each
/// anchor is at
fn parse_chapter(html: &str, name: &str) -> (Vec<Block>, HashMap<String, usize>) {
    let mut out = Writer::default();
    let mut anchors = HashMap::new();
    // Inside an element that is not shown
    let mut skip: Option<&str> = None;
    let body = html.find("<body").map_or(html, |at| &html[at..]);
    for token in tokens(body) {
        if let Some(name) = skip {
            if token == Token::Close(name) {
                skip = None;
            }
            continue;
        }
        if let Token::Open(_, attributes, _) = token
            && let Some(id) = attribute(attributes, "id")
        {
            anchors.insert(id, out.blocks.len());
        }
        match token {
            Token::Open(name @ ("script" | "style" | "title" | "head"), _, false) => skip = Some(name),
            Token::Open(name @ ("h1" | "h2" | "h3" | "h4" | "h5" | "h6"), _, false) => {
                out.end();
                out.heading = name[1..].parse().ok();
            }
            Token::Close("h1" | "h2" | "h3" | "h4" | "h5" | "h6") => {
                out.end();
                out.heading = None;
            }
            Token::Open("p" | "div" | "section" | "article" | "tr" | "dt" | "dd" | "figure" | "figcaption", attributes, _) => {
                out.end();
                out.centered = attribute(attributes, "style").is_some_and(|style| style.contains("center"))
                    || attribute(attributes, "class").is_some_and(|class| class.to_lowercase().contains("center"));
            }
            Token::Close("p" | "div" | "section" | "article" | "tr" | "dt" | "dd" | "figure" | "figcaption") => {
                out.end();
                out.centered = false;
            }
            Token::Open("td" | "th", ..) if !out.spans.is_empty() => out.push("   ".into()),
            Token::Open("br", ..) => out.push("\n".into()),
            Token::Open("hr", ..) => {
                out.end();
                out.blocks.push(Block::Rule);
            }
            Token::Open("pre", ..) => {
                out.end();
                out.pre = true;
            }
            Token::Close("pre") => {
                out.end();
                out.pre = false;
            }
            Token::Open("blockquote", ..) => {
                out.end();
                out.indent += 1;
            }
            Token::Close("blockquote") => {
                out.end();
                out.indent = out.indent.saturating_sub(1);
            }
            Token::Open(name @ ("ul" | "ol"), ..) => {
                out.end();
                out.indent += 1;
                out.lists.push((name == "ol").then_some(1));
            }
            Token::Close("ul" | "ol") => {
                out.end();
                out.indent = out.indent.saturating_sub(1);
                out.lists.pop();
            }
            Token::Open("li", ..) => {
                out.end();
                let mark = match out.lists.last_mut() {
                    Some(Some(number)) => {
                        *number += 1;
                        format!("{}. ", *number - 1)
                    }
                    _ => "• ".to_string(),
                };
                out.push(mark);
            }
            Token::Close("li") => out.end(),
            Token::Open("b" | "strong", _, false) => out.bold += 1,
            Token::Close("b" | "strong") => out.bold = out.bold.saturating_sub(1),
            Token::Open("i" | "em" | "cite", _, false) => out.italic += 1,
            Token::Close("i" | "em" | "cite") => out.italic = out.italic.saturating_sub(1),
            Token::Open("sup" | "sub" | "small", _, false) => out.small += 1,
            Token::Close("sup" | "sub" | "small") => out.small = out.small.saturating_sub(1),
            Token::Open("img" | "image", attributes, _) => {
                if let Some(source) = attribute(attributes, "src").or_else(|| attribute(attributes, "href"))
                    && !source.contains("://")
                {
                    out.end();
                    out.blocks.push(Block::Image(resolve(name, &source).0));
                }
            }
            Token::Text(text) => out.text(text),
            _ => {}
        }
    }
    out.end();
    (out.blocks, anchors)
}

fn length(blocks: &[Block]) -> usize {
    blocks
        .iter()
        .map(|block| match block {
            Block::Heading(_, text) => text.chars().count(),
            Block::Paragraph { spans, .. } => spans.iter().map(|span| span.text.chars().count()).sum(),
            Block::Image(_) => 400,
            Block::Rule => 0,
        })
        .sum()
}

/// The whole book at `path`; blocks
pub fn open(path: &Path) -> Result<Book, String> {
    let package = package(path)?;
    let mut files = entries(path, |name| !name.ends_with('/'))?;
    let toc = package.toc.as_ref().and_then(|name| {
        files.get(name).map(|xml| parse_toc(&String::from_utf8_lossy(xml), name))
    });
    let toc = toc.unwrap_or_default();
    let mut chapters: Vec<Chapter> = Vec::new();
    for name in &package.spine {
        // The contents are in the menu
        let Some(html) = files.get(name).filter(|_| package.toc.as_ref() != Some(name)) else {
            continue;
        };
        let (mut blocks, anchors) = parse_chapter(&String::from_utf8_lossy(html), name);
        // One file may hold several chapters, each at its anchor
        let mut starts: Vec<(usize, &str)> = toc
            .iter()
            .filter(|(_, file, _)| file == name)
            .map(|(title, _, anchor)| (anchors.get(anchor).copied().unwrap_or(0), title.as_str()))
            .collect();
        starts.sort_by_key(|(at, _)| *at);
        starts.dedup_by_key(|(at, _)| *at);
        let mut parts = Vec::new();
        for (at, title) in starts.into_iter().rev() {
            if at < blocks.len() {
                parts.push((Some(title.to_string()), blocks.split_off(at)));
            }
        }
        if !blocks.is_empty() {
            parts.push((None, blocks));
        }
        chapters.extend(
            parts.into_iter().rev().map(|(title, blocks)| Chapter { title, length: length(&blocks).max(1), blocks }),
        );
    }
    if chapters.is_empty() {
        return Err("This book has no text".into());
    }
    let used: std::collections::HashSet<&String> = chapters
        .iter()
        .flat_map(|chapter| &chapter.blocks)
        .filter_map(|block| match block {
            Block::Image(name) => Some(name),
            _ => None,
        })
        .collect();
    files.retain(|name, _| used.contains(name));
    Ok(Book { title: package.title, chapters, images: files })
}

/// The writer, summary and genres of any book or comic; blocks
pub fn info(path: &Path) -> Info {
    if is_epub(path) {
        return package(path).map(|package| package.info).unwrap_or_default();
    }
    if crate::comic::is_comic(path) {
        return crate::comic::info(path);
    }
    Info::default()
}

/// The genre in a library's subject line, as "Fantasy fiction" in "Fantasy
/// fiction -- Juvenile fiction"; none for a character or a long phrase
fn genre(subject: &str) -> Option<String> {
    let genre = subject.split(" -- ").next()?.split(" / ").last()?.trim();
    (!genre.is_empty() && !genre.contains('(') && genre.chars().count() <= 28).then(|| genre.to_string())
}

/// The cover of a comic, book or audiobook as an image file; blocks
pub fn cover(path: &Path) -> Option<Vec<u8>> {
    if crate::comic::is_comic(path) {
        return crate::comic::cover(path);
    }
    if is_pdf(path) {
        return crate::pdf::Document::open(path).ok()?.page(0, 1024.);
    }
    if is_epub(path) {
        let name = package(path).ok()?.cover?;
        let wanted = name.clone();
        return entries(path, move |entry| entry == wanted).ok()?.remove(&name);
    }
    crate::audiobook::cover(path)
}

pub fn is_epub(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("epub"))
}

pub fn is_pdf(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

/// Where `chapters` are `thousandths` of the way through: the chapter, and
/// how far into it from 0 to 1
pub fn position(chapters: &[Chapter], thousandths: usize) -> (usize, f64) {
    let total: usize = chapters.iter().map(|chapter| chapter.length).sum();
    let mut left = total as f64 * thousandths as f64 / 1000.;
    for (index, chapter) in chapters.iter().enumerate() {
        let length = chapter.length as f64;
        if left < length || index + 1 == chapters.len() {
            return (index, (left / length).clamp(0., 1.));
        }
        left -= length;
    }
    (0, 0.)
}

/// The opposite of [`position`], from 0 to 999
pub fn thousandths(chapters: &[Chapter], chapter: usize, part: f64) -> usize {
    let total: usize = chapters.iter().map(|chapter| chapter.length).sum();
    let before: usize = chapters.iter().take(chapter).map(|chapter| chapter.length).sum();
    let here = chapters.get(chapter).map_or(0., |chapter| chapter.length as f64 * part.clamp(0., 1.));
    (((before as f64 + here) / total.max(1) as f64 * 1000.).ceil() as usize).min(999)
}

/// Books each stand alone, unlike the numbered comics of a series
pub fn shelve(books: impl IntoIterator<Item = PathBuf>) -> Vec<crate::comic::Series> {
    books
        .into_iter()
        .map(|book| crate::comic::Series { id: book.clone(), name: crate::comic::title(&book), books: vec![book] })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genres_are_short() {
        assert_eq!(genre("Imaginary places -- Juvenile fiction").as_deref(), Some("Imaginary places"));
        assert_eq!(genre("Fiction / Fantasy / Epic").as_deref(), Some("Epic"));
        assert_eq!(genre("Alice (Fictitious character from Carroll) -- Juvenile fiction"), None);
        assert_eq!(genre(" "), None);
    }

    #[test]
    fn reads_the_package() {
        let xml = r#"<package><metadata><dc:title>A &amp; B</dc:title><dc:creator>Ann</dc:creator><dc:creator>Bo</dc:creator>
            <dc:description>&lt;p&gt;Hello&lt;/p&gt;</dc:description><meta name="cover" content="c"/></metadata>
            <manifest><item id="c" href="img/a%20b.jpg" media-type="image/jpeg"/><item id="t" href="toc.ncx"/>
            <item id="1" href="text/1.xhtml"/><item id="2" href="text/2.xhtml"/></manifest>
            <spine toc="t"><itemref idref="1"/><itemref idref="2" linear="no"/></spine></package>"#;
        let package = parse_package(xml, "OEBPS/content.opf");
        assert_eq!(package.title.as_deref(), Some("A & B"));
        assert_eq!(package.info.writer.as_deref(), Some("Ann, Bo"));
        assert_eq!(package.info.summary.as_deref(), Some("Hello"));
        assert_eq!(package.cover.as_deref(), Some("OEBPS/img/a b.jpg"));
        assert_eq!(package.toc.as_deref(), Some("OEBPS/toc.ncx"));
        assert_eq!(package.spine, ["OEBPS/text/1.xhtml"]);
    }

    #[test]
    fn reads_a_chapter() {
        let html = r#"<html><head><title>x</title></head><body><h1 id="a">One  <br/>Two</h1>
            <p>Plain <i>slanted</i>&nbsp;and
            <b>bold</b>.</p><script>alert("<p>no</p>")</script><ol><li>First</li></ol><img src="../i/x.png"/>
            <p id="z"><!-- > --></p></body></html>"#;
        let (blocks, anchors) = parse_chapter(html, "t/1.xhtml");
        assert_eq!(blocks[0], Block::Heading(1, "One Two".into()));
        let Block::Paragraph { spans, .. } = &blocks[1] else { panic!() };
        assert_eq!(spans.iter().map(|span| span.text.as_str()).collect::<String>(), "Plain slanted\u{a0}and bold.");
        assert!(spans[1].italic);
        let Block::Paragraph { spans, indent, .. } = &blocks[2] else { panic!() };
        assert_eq!((spans[0].text.as_str(), *indent), ("1. First", 1));
        assert_eq!(blocks[3], Block::Image("i/x.png".into()));
        assert_eq!(anchors["z"], 4);
    }

    #[test]
    fn reads_contents() {
        let nav = r##"<nav epub:type="landmarks"><a href="x.html">No</a></nav><nav epub:type="toc"><ol><li><a href="a.html#s">
            The <b>End</b></a></li></ol></nav>"##;
        assert_eq!(parse_toc(nav, "b/nav.xhtml"), [("The End".into(), "b/a.html".into(), "s".into())]);
        let ncx = r#"<navPoint><navLabel><text>One</text></navLabel><content src="1.html"/></navPoint>"#;
        assert_eq!(parse_toc(ncx, "toc.ncx"), [("One".into(), "1.html".into(), String::new())]);
    }

    #[test]
    fn positions_come_back() {
        let chapters: Vec<Chapter> =
            [100, 300, 600].map(|length| Chapter { length, ..Chapter::default() }).into_iter().collect();
        assert_eq!(position(&chapters, 0), (0, 0.));
        assert_eq!(position(&chapters, 100), (1, 0.));
        assert_eq!(position(&chapters, 700), (2, 0.5));
        assert_eq!(thousandths(&chapters, 2, 0.5), 700);
        assert_eq!(thousandths(&chapters, 2, 1.), 999);
    }

    #[test]
    fn broken_tags_end() {
        assert!(tokens("<p <<a href='x").count() < 5);
        assert_eq!(attribute(" href", "href"), None);
        assert_eq!(attribute(" a='>' b=\"2\"", "b").as_deref(), Some("2"));
    }
}
