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

//! Posters and episode names from the internet, for the gallery's films and
//! shows, from services that need no account: TVmaze for shows and the
//! iTunes Store for films, and AniList for comics. Only the name is sent. What
//! comes back is kept in the cache, so each is looked up once.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::config;
use crate::deps::*;
use gio::prelude::*;
use soup::prelude::*;

/// A show as TVmaze knows it
#[derive(Debug, Clone, Default)]
pub struct Show {
    pub poster: Option<String>,
    /// Episode names by season and number
    pub episodes: HashMap<(u32, u32), String>,
}

fn session() -> soup::Session {
    let session = soup::Session::new();
    session.set_user_agent(&format!("Blick/{}", config::VERSION));
    session.set_timeout(15);
    session
}

async fn get(url: &str) -> Option<glib::Bytes> {
    let message = soup::Message::new("GET", url).ok()?;
    let bytes = session()
        .send_and_read_future(&message, glib::Priority::LOW)
        .await
        .ok()?;
    (message.status() == soup::Status::Ok).then_some(bytes)
}

fn cache_path(kind: &str, name: &str) -> PathBuf {
    let key = glib::compute_checksum_for_string(glib::ChecksumType::Md5, name.to_lowercase().as_str())
        .map(|x| x.to_string())
        .unwrap_or_default();
    glib::user_cache_dir()
        .join("blick")
        .join("media-info")
        .join(format!("{kind}-{key}.json"))
}

fn read_cache(kind: &str, name: &str) -> Option<serde_json::Value> {
    serde_json::from_slice(&std::fs::read(cache_path(kind, name)).ok()?).ok()
}

fn write_cache(kind: &str, name: &str, value: &serde_json::Value) {
    let path = cache_path(kind, name);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, value.to_string());
}

/// Whether the user allows looking names up on the internet
pub fn allowed() -> bool {
    crate::application::LpApplication::default()
        .settings()
        .boolean("download-media-info")
}

/// The show called `name`: its poster and episode names
pub async fn show(name: &str) -> Option<Show> {
    let json = match read_cache("show", name) {
        Some(json) => json,
        None => {
            if !allowed() {
                return None;
            }
            let url = format!(
                "https://api.tvmaze.com/singlesearch/shows?q={}&embed=episodes",
                glib::Uri::escape_string(name, None, false)
            );
            let json: serde_json::Value = match get(&url).await {
                Some(bytes) => serde_json::from_slice(&bytes).ok()?,
                // Not found is remembered too, so it is not asked again
                None => serde_json::Value::Null,
            };
            write_cache("show", name, &json);
            json
        }
    };
    if json.is_null() {
        return None;
    }
    let poster = json["image"]["original"]
        .as_str()
        .or_else(|| json["image"]["medium"].as_str())
        .map(str::to_owned);
    let episodes = json["_embedded"]["episodes"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|episode| {
                    let season = episode["season"].as_u64()? as u32;
                    let number = episode["number"].as_u64()? as u32;
                    let name = episode["name"].as_str()?.to_owned();
                    Some(((season, number), name))
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Show { poster, episodes })
}

/// The poster of the film called `title`, from `year` when known
pub async fn movie_poster(title: &str, year: Option<u32>) -> Option<String> {
    let key = format!("{title} {}", year.map(|x| x.to_string()).unwrap_or_default());
    let json = match read_cache("movie", &key) {
        Some(json) => json,
        None => {
            if !allowed() {
                return None;
            }
            let url = format!(
                "https://itunes.apple.com/search?media=movie&entity=movie&limit=5&term={}",
                glib::Uri::escape_string(title, None, false)
            );
            let json: serde_json::Value = match get(&url).await {
                Some(bytes) => serde_json::from_slice(&bytes).ok()?,
                None => serde_json::Value::Null,
            };
            write_cache("movie", &key, &json);
            json
        }
    };
    let Some(results) = json["results"].as_array().filter(|results| !results.is_empty()) else {
        return wikipedia_poster(title, year).await;
    };
    // The one from the same year, else the first
    let result = results
        .iter()
        .find(|result| {
            year.is_some_and(|year| {
                result["releaseDate"].as_str().is_some_and(|date| date.starts_with(&year.to_string()))
            })
        })
        .or(results.first())?;
    // The store's pictures come in any size: one of poster shape
    let artwork = result["artworkUrl100"].as_str()?;
    Some(artwork.replace("100x100bb", "600x900bb"))
}

/// The picture of a film's Wikipedia article, which is mostly its poster
async fn wikipedia_poster(title: &str, year: Option<u32>) -> Option<String> {
    let mut pages = Vec::new();
    if let Some(year) = year {
        pages.push(format!("{title} ({year} film)"));
    }
    pages.push(format!("{title} (film)"));
    pages.push(title.to_owned());
    for page in pages {
        let json = match read_cache("wikipedia", &page) {
            Some(json) => json,
            None => {
                if !allowed() {
                    return None;
                }
                let url = format!(
                    "https://en.wikipedia.org/api/rest_v1/page/summary/{}",
                    glib::Uri::escape_string(&page.replace(' ', "_"), None, false)
                );
                let json = match get(&url).await {
                    Some(bytes) => serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
                    None => serde_json::Value::Null,
                };
                write_cache("wikipedia", &page, &json);
                json
            }
        };
        // Only articles about films, not a word that happens to match
        let film = json["description"]
            .as_str()
            .is_some_and(|description| description.to_lowercase().contains("film"));
        if film && let Some(url) = json["originalimage"]["source"].as_str() {
            return Some(url.to_owned());
        }
    }
    None
}

/// The picture at `url`
pub async fn image(url: &str) -> Option<gdk::Texture> {
    let bytes = get(url).await?;
    gdk::Texture::from_bytes(&bytes).ok()
}

/// A comic as AniList knows it
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Comic {
    pub writer: Option<String>,
    pub summary: Option<String>,
    pub genres: Vec<String>,
}

const COMIC_QUERY: &str = "query($search:String){Page(perPage:8){media(search:$search,type:MANGA){\
title{romaji english native}synonyms description(asHtml:false)genres \
staff(perPage:6,sort:RELEVANCE){edges{role node{name{full}}}}}}}";

/// The comic called `name`, asked only when the user turned that on
pub async fn comic(name: &str) -> Option<Comic> {
    let settings = crate::application::LpApplication::default().settings();
    if name.trim().is_empty() || !settings.boolean("comic-descriptions") {
        return None;
    }
    let json = match read_cache("comic", name) {
        Some(json) => json,
        None => {
            let body = serde_json::json!({ "query": COMIC_QUERY, "variables": { "search": name } }).to_string();
            let message = soup::Message::new("POST", "https://graphql.anilist.co").ok()?;
            message.set_request_body_from_bytes(
                Some("application/json"),
                Some(&glib::Bytes::from_owned(body.into_bytes())),
            );
            let bytes = session().send_and_read_future(&message, glib::Priority::LOW).await.ok()?;
            // Too many questions, or no answer: asked again another time
            if message.status() != soup::Status::Ok {
                tracing::debug!("AniList answered {:?}", message.status());
                return None;
            }
            let json: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            write_cache("comic", name, &json);
            json
        }
    };
    best_comic(name, &json)
}

/// The comic in AniList's answer that has just the name asked for, not one
/// that only sounds like it
fn best_comic(name: &str, json: &serde_json::Value) -> Option<Comic> {
    let plain = |text: &str| text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let list = json["data"]["Page"]["media"].as_array()?;
    let has_name = |media: &serde_json::Value, same: &dyn Fn(&str) -> bool| {
        let titles = ["romaji", "english", "native"].map(|kind| media["title"][kind].as_str());
        let others = media["synonyms"].as_array().into_iter().flatten().map(|name| name.as_str());
        titles.into_iter().chain(others).flatten().any(same)
    };
    let exact = |title: &str| title.trim().to_lowercase() == name.trim().to_lowercase();
    let wanted = plain(name);
    let near = |title: &str| !wanted.is_empty() && plain(title) == wanted;
    let media = list
        .iter()
        .find(|media| has_name(media, &exact))
        .or_else(|| list.iter().find(|media| has_name(media, &near)))?;
    let edges = media["staff"]["edges"].as_array();
    let writer = edges.into_iter().flatten().find_map(|edge| {
        let role = edge["role"].as_str()?;
        (role.starts_with("Story") || role.starts_with("Original Story"))
            .then(|| edge["node"]["name"]["full"].as_str().map(str::to_owned))
            .flatten()
    });
    Some(Comic {
        writer,
        summary: media["description"].as_str().map(without_tags).filter(|text| !text.is_empty()),
        genres: media["genres"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|genre| genre.as_str().map(str::to_owned))
            .collect(),
    })
}

/// `html` as plain text: AniList's descriptions have line breaks and
/// italics as tags
fn without_tags(html: &str) -> String {
    let mut text = String::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        text.push_str(&rest[..start]);
        // A lone "<" is not a tag
        let end = rest[start..].find('>').filter(|_| {
            rest[start + 1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/')
        });
        match end {
            Some(end) => {
                if rest[start..].starts_with("<br") {
                    text.push('\n');
                }
                rest = &rest[start + end + 1..];
            }
            None => {
                text.push('<');
                rest = &rest[start + 1..];
            }
        }
    }
    text.push_str(rest);
    let text = crate::comic::unescape(&text);
    // At most one empty line in a row
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines().map(str::trim) {
        if !(line.is_empty() && lines.last().is_none_or(|last| last.is_empty())) {
            lines.push(line);
        }
    }
    lines.join("\n").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comic_with_the_same_name() {
        let json = serde_json::json!({ "data": { "Page": { "media": [
            { "title": { "romaji": "BLAME" }, "description": "One-shot" },
            {
                "title": { "romaji": "BLAME!", "english": null },
                "synonyms": ["Buramu!"],
                "description": "In a <i>future</i> Earth<br>\n<br><br>1 < 2 &amp; more",
                "genres": ["Action"],
                "staff": { "edges": [
                    { "role": "Translator", "node": { "name": { "full": "A" } } },
                    { "role": "Story & Art", "node": { "name": { "full": "Tsutomu Nihei" } } }
                ] }
            }
        ] } } });
        let comic = best_comic("Blame!", &json).unwrap();
        assert_eq!(comic.writer.as_deref(), Some("Tsutomu Nihei"));
        assert_eq!(comic.summary.as_deref(), Some("In a future Earth\n\n1 < 2 & more"));
        assert_eq!(comic.genres, ["Action"]);
        assert_eq!(best_comic("blame", &json).unwrap().summary.as_deref(), Some("One-shot"));
        assert_eq!(best_comic("buramu", &json).unwrap(), comic);
        assert_eq!(best_comic("Blame Academy", &json), None);
        assert_eq!(best_comic("x", &serde_json::Value::Null), None);
    }
}
