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
//! iTunes Store for films. Only the name of the show or film is sent. What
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
