// Copyright (c) 2026 Blick contributors
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Films and shows from Jellyfin, comics and books from Komga and Kavita,
//! and where each was left, kept the same here and on the server

use super::*;
use crate::comic::Progress;

// Jellyfin

/// How Blick names itself to Jellyfin, with the sign-in's `token`
pub(super) fn jellyfin_headers(account: &Account, token: &str) -> Vec<(String, String)> {
    let token = if token.is_empty() { String::new() } else { format!(", Token=\"{token}\"") };
    vec![(
        "Authorization".into(),
        format!(
            "MediaBrowser Client=\"Blick\", Device=\"Blick\", DeviceId=\"{}\", Version=\"{}\"{token}",
            account.id,
            config::VERSION
        ),
    )]
}

/// A sign-in from Jellyfin's answer to one
fn jellyfin_login(account: &Account, json: &serde_json::Value) -> Result<Login, String> {
    let token = json["AccessToken"].as_str().ok_or("Unexpected answer")?;
    Ok(Login {
        headers: jellyfin_headers(account, token),
        download: token.to_string(),
        user: json["User"]["Id"].as_str().unwrap_or_default().to_string(),
        ..Login::default()
    })
}

/// Begins every kept token, where others keep a password
const TOKEN: &str = "jellyfin-token:";

pub(super) async fn jellyfin_sign_in(account: &Account, secret: &str) -> Result<Login, String> {
    if let Some((token, user)) = secret.strip_prefix(TOKEN).and_then(|kept| kept.split_once(':')) {
        return Ok(Login {
            headers: jellyfin_headers(account, token),
            download: token.to_string(),
            user: user.to_string(),
            ..Login::default()
        });
    }
    let body = serde_json::json!({ "Username": account.user, "Pw": secret }).to_string();
    let answer = send(
        "POST",
        &format!("{}/Users/AuthenticateByName", account.url),
        &jellyfin_headers(account, ""),
        Some(("application/json", body.as_bytes())),
    )
    .await?;
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    jellyfin_login(account, &answer.json()?)
}

pub(super) async fn list_jellyfin(account: &Account) -> Result<Vec<Photo>, String> {
    const PAGE: usize = 500;
    let user = login(account).await?.user;
    let mut photos = Vec::new();
    let mut start = 0;
    loop {
        let url = format!(
            "{}/Items?userId={user}&recursive=true&includeItemTypes=Movie,Episode,Video&fields=DateCreated&enableUserData=true&startIndex={start}&limit={PAGE}&sortBy=SortName",
            account.url
        );
        let answer = request(account, "GET", &url, None).await?;
        if answer.status >= 300 {
            return Err(failed(&answer));
        }
        let json = answer.json()?;
        let items = json["Items"].as_array().ok_or("Unexpected answer")?;
        photos.extend(items.iter().filter_map(jellyfin_item));
        start += PAGE;
        if items.len() < PAGE {
            return Ok(photos);
        }
    }
}

fn jellyfin_item(item: &serde_json::Value) -> Option<Photo> {
    let id = item["Id"].as_str()?;
    let name = item["Name"].as_str().unwrap_or_default().replace('/', "-");
    let name = match item["Type"].as_str() {
        // Named as the library knows episodes and films by
        Some("Episode") => format!(
            "{} S{:02}E{:02} {name}.mkv",
            item["SeriesName"].as_str().unwrap_or_default().replace('/', "-"),
            item["ParentIndexNumber"].as_i64().unwrap_or(0),
            item["IndexNumber"].as_i64()?,
        ),
        _ => match item["ProductionYear"].as_i64() {
            Some(year) => format!("{name} ({year}).mkv"),
            None => format!("{name}.mkv"),
        },
    };
    let seconds = |ticks: &serde_json::Value| ticks.as_i64().map_or(0, |ticks| ticks / 10_000_000);
    let state = &item["UserData"];
    let date = item["DateCreated"].as_str().and_then(iso_seconds).unwrap_or_default();
    Some(Photo {
        id: id.to_string(),
        name: file_name(&name, id),
        // The show's poster is under its own id
        source: format!("{id}:{}", item["SeriesId"].as_str().unwrap_or_default()),
        date,
        video: true,
        duration: u32::try_from(seconds(&item["RunTimeTicks"])).ok().filter(|seconds| *seconds > 0),
        modified: date,
        favorite: state["IsFavorite"].as_bool(),
        watched: Some((
            seconds(&state["PlaybackPositionTicks"]),
            state["Played"].as_bool() == Some(true),
        )),
        ..Photo::default()
    })
}

/// Where the video at `path` plays from, when its server streams it: only
/// downloaded ones play from this computer
pub async fn stream(path: &Path) -> Option<String> {
    if !is_missing(path) {
        return None;
    }
    let (account, source) = find(path).filter(|(account, _)| account.service == Service::Jellyfin)?;
    let token = login(&account).await.ok()?.download;
    let id = source.split(':').next()?;
    Some(format!("{}/Videos/{id}/stream?static=true&ApiKey={token}", account.url))
}

/// Whether videos at `path` are streamed rather than downloaded
pub fn is_streamed(path: &Path) -> bool {
    is_missing(path) && find(path).is_some_and(|(account, _)| account.service == Service::Jellyfin)
}

/// Whether `path` is from a server that has films and shows only
pub fn is_film(path: &Path) -> bool {
    is_remote(path)
        && accounts().iter().any(|account| account.service == Service::Jellyfin && path.starts_with(account.dir()))
}

/// The poster of the show an episode at `path` belongs to
pub async fn show_poster(path: &Path) -> Option<glib::Bytes> {
    let (account, source) = find(path).filter(|(account, _)| account.service == Service::Jellyfin)?;
    let series = source.split(':').nth(1).filter(|id| !id.is_empty())?;
    let url = format!("{}/Items/{series}/Images/Primary?maxHeight=900", account.url);
    let answer = request(&account, "GET", &url, None).await.ok()?;
    (answer.status == 200).then_some(answer.body)
}

/// Tells Jellyfin how far the video at `path` was watched; all of it when
/// `watched`
pub fn watched(path: &Path, seconds: f64, watched: bool) {
    let Some((account, source)) = find(path).filter(|(account, _)| account.service == Service::Jellyfin) else {
        return;
    };
    glib::spawn_future_local(async move {
        let id = source.split(':').next().unwrap_or_default();
        let user = login(&account).await.map(|login| login.user).unwrap_or_default();
        let body = serde_json::json!({
            "PlaybackPositionTicks": if watched { 0 } else { (seconds * 1e7) as i64 },
            "Played": watched,
        })
        .to_string();
        let url = format!("{}/UserItems/{id}/UserData?userId={user}", account.url);
        match request(&account, "POST", &url, Some(("application/json", body.as_bytes()))).await {
            Ok(answer) if answer.status < 300 => {}
            Ok(answer) => tracing::warn!("Jellyfin did not keep the position: {}", failed(&answer)),
            Err(err) => tracing::warn!("Jellyfin did not keep the position: {err}"),
        }
    });
}

/// Quick Connect: a code to allow in Jellyfin, on a phone or in the browser,
/// where Blick needs no password
pub struct QuickConnect {
    pub code: String,
    secret: String,
    account: Account,
}

pub async fn quick_connect(url: &str) -> Result<QuickConnect, String> {
    let account = Account::new(Service::Jellyfin, url, "");
    let headers = jellyfin_headers(&account, "");
    let mut answer = send("POST", &format!("{}/QuickConnect/Initiate", account.url), &headers, None).await?;
    // Older servers
    if answer.status == 405 {
        answer = send("GET", &format!("{}/QuickConnect/Initiate", account.url), &headers, None).await?;
    }
    if answer.status >= 300 {
        return Err("Quick Connect is turned off on this server".into());
    }
    let json = answer.json()?;
    let text = |name: &str| json[name].as_str().map(str::to_string).ok_or("Unexpected answer");
    Ok(QuickConnect { code: text("Code")?, secret: text("Secret")?, account })
}

/// Waits until the code of `quick` is allowed, and adds the account
pub async fn quick_connect_finish(mut quick: QuickConnect) -> Result<(), String> {
    let headers = jellyfin_headers(&quick.account, "");
    let secret = glib::Uri::escape_string(&quick.secret, None, false);
    for _ in 0..100 {
        glib::timeout_future_seconds(3).await;
        let url = format!("{}/QuickConnect/Connect?secret={secret}", quick.account.url);
        let answer = send("GET", &url, &headers, None).await?;
        if answer.status >= 300 {
            return Err("The code is no longer valid".into());
        }
        if answer.json()?["Authenticated"].as_bool() != Some(true) {
            continue;
        }
        let body = serde_json::json!({ "Secret": quick.secret }).to_string();
        let url = format!("{}/Users/AuthenticateWithQuickConnect", quick.account.url);
        let answer = send("POST", &url, &headers, Some(("application/json", body.as_bytes()))).await?;
        if answer.status >= 300 {
            return Err(failed(&answer));
        }
        let json = answer.json()?;
        quick.account.user = json["User"]["Name"].as_str().unwrap_or_default().to_string();
        let login = jellyfin_login(&quick.account, &json)?;
        let kept = format!("{TOKEN}{}:{}", login.download, login.user);
        return add_account(quick.account, &kept).await.map(|_| ());
    }
    Err("The code was not allowed in time".into())
}

// Komga

/// The extension of a file the server names, or the one of its `kind`
fn book_extension(name: &str, kind: &str) -> Option<&'static str> {
    let known = ["cbz", "cbr", "cb7", "cbt", "epub", "pdf"];
    let extension = name.rsplit('.').next().unwrap_or_default().to_lowercase();
    known.into_iter().find(|known| *known == extension).or(match kind {
        "application/zip" => Some("cbz"),
        "application/x-rar-compressed" => Some("cbr"),
        "application/epub+zip" => Some("epub"),
        "application/pdf" => Some("pdf"),
        _ => None,
    })
}

pub(super) async fn list_komga(account: &Account) -> Result<Vec<Photo>, String> {
    let mut photos = Vec::new();
    for page in 0.. {
        let url = format!("{}/api/v1/books?size=500&page={page}&media_status=READY", account.url);
        let answer = request(account, "GET", &url, None).await?;
        if answer.status >= 300 {
            return Err(failed(&answer));
        }
        let json = answer.json()?;
        for book in json["content"].as_array().ok_or("Unexpected answer")? {
            photos.extend(komga_book(book));
        }
        if json["last"].as_bool() != Some(false) {
            break;
        }
    }
    Ok(photos)
}

fn komga_book(book: &serde_json::Value) -> Option<Photo> {
    let id = book["id"].as_str()?;
    let file = book["url"].as_str().unwrap_or_default();
    let extension = book_extension(file, book["media"]["mediaType"].as_str().unwrap_or_default())?;
    let name = book["metadata"]["title"].as_str().filter(|title| !title.is_empty()).or(book["name"].as_str())?;
    let modified = book["fileLastModified"].as_str().and_then(iso_seconds).unwrap_or_default();
    let progress = &book["readProgress"];
    Some(Photo {
        id: id.to_string(),
        name: file_name(&format!("{}.{extension}", name.replace('/', "-")), id),
        source: id.to_string(),
        date: modified,
        modified,
        series: Some((
            book["seriesTitle"].as_str().unwrap_or(name).to_string(),
            book["metadata"]["numberSort"].as_f64().or(book["number"].as_f64()).unwrap_or(0.),
        )),
        reading: Some(Reading {
            // Counted from 1 there
            page: progress["page"].as_u64().unwrap_or(1).saturating_sub(1) as usize,
            pages: book["media"]["pagesCount"].as_u64().unwrap_or(0) as usize,
            read: progress["completed"].as_bool() == Some(true),
            at: progress["readDate"].as_str().or(progress["lastModified"].as_str()).and_then(iso_seconds).unwrap_or(0),
        }),
        ..Photo::default()
    })
}

// Kavita

/// Signs in with the user's API key
pub(super) async fn kavita_sign_in(account: &Account, key: &str) -> Result<Login, String> {
    let key_text = glib::Uri::escape_string(key, None, false);
    let url = format!("{}/api/Plugin/authenticate?apiKey={key_text}&pluginName=Blick", account.url);
    let answer = send("POST", &url, &[], Some(("application/json", b"{}"))).await?;
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    let json = answer.json()?;
    let token = json["token"].as_str().ok_or("Unexpected answer")?;
    Ok(Login {
        headers: vec![("Authorization".into(), format!("Bearer {token}"))],
        // Pictures are asked for with the key itself
        preview: key_text.to_string(),
        ..Login::default()
    })
}

pub(super) async fn list_kavita(account: &Account) -> Result<Vec<Photo>, String> {
    const PAGE: usize = 200;
    let body = serde_json::json!({
        "id": 0, "name": "", "statements": [], "combination": 1, "limitTo": 0,
        "sortOptions": { "sortField": 1, "isAscending": true },
    })
    .to_string();
    let mut photos = Vec::new();
    for page in 1.. {
        let url = format!("{}/api/Series/all-v2?PageNumber={page}&PageSize={PAGE}", account.url);
        let answer = request(account, "POST", &url, Some(("application/json", body.as_bytes()))).await?;
        if answer.status >= 300 {
            return Err(failed(&answer));
        }
        let serde_json::Value::Array(list) = answer.json()? else {
            return Err("Unexpected answer".into());
        };
        for series in &list {
            let Some(id) = series["id"].as_i64() else { continue };
            let answer = request(account, "GET", &format!("{}/api/Series/volumes?seriesId={id}", account.url), None).await?;
            if answer.status >= 300 {
                return Err(failed(&answer));
            }
            for volume in answer.json()?.as_array().into_iter().flatten() {
                for chapter in volume["chapters"].as_array().into_iter().flatten() {
                    photos.extend(kavita_chapter(series, volume, chapter));
                }
            }
        }
        if list.len() < PAGE {
            break;
        }
    }
    Ok(photos)
}

fn kavita_chapter(series: &serde_json::Value, volume: &serde_json::Value, chapter: &serde_json::Value) -> Option<Photo> {
    let id = chapter["id"].as_i64()?;
    // Several files come as one ZIP of them, which is no comic
    let files = chapter["files"].as_array()?;
    let [file] = files.as_slice() else { return None };
    let path = file["filePath"].as_str().unwrap_or_default();
    let extension = book_extension(path, "")?;
    let stem = path.rsplit(['/', '\\']).next()?.rsplit_once('.')?.0;
    let modified = chapter["createdUtc"].as_str().or(chapter["created"].as_str()).and_then(iso_seconds).unwrap_or_default();
    let number = |value: &serde_json::Value| value.as_f64().filter(|number| number.abs() < 90_000.);
    let pages = chapter["pages"].as_u64().unwrap_or(0) as usize;
    let page = chapter["pagesRead"].as_u64().unwrap_or(0) as usize;
    Some(Photo {
        id: id.to_string(),
        name: file_name(&format!("{stem}.{extension}"), &id.to_string()),
        source: format!("{id}:{}:{}:{}", volume["id"], series["id"], series["libraryId"]),
        date: modified,
        modified,
        series: Some((
            series["name"].as_str().unwrap_or(stem).to_string(),
            number(&volume["minNumber"]).unwrap_or(0.) * 1000. + number(&chapter["minNumber"]).unwrap_or(0.),
        )),
        reading: Some(Reading {
            page: page.min(pages.saturating_sub(1)),
            pages,
            read: pages > 0 && page >= pages,
            at: chapter["lastReadingProgressUtc"].as_str().or(chapter["lastReadingProgress"].as_str()).and_then(iso_seconds).filter(|at| *at > 0).unwrap_or(0),
        }),
        ..Photo::default()
    })
}

// Where books were left

/// Sends where the book at `path` was left to its server
async fn send_progress(account: &Account, source: &str, epub: bool, progress: Progress) -> Result<(), String> {
    let (method, url, body) = match account.service {
        Service::Komga => {
            // E-books are kept by how much was read here, by page there
            if epub && !progress.read {
                return Ok(());
            }
            let body = if progress.read {
                serde_json::json!({ "completed": true })
            } else {
                serde_json::json!({ "page": progress.page + 1, "completed": false })
            };
            ("PATCH", format!("{}/api/v1/books/{source}/read-progress", account.url), body)
        }
        Service::Kavita => {
            let parts: Vec<i64> = source.split(':').filter_map(|part| part.parse().ok()).collect();
            let [chapter, volume, series, library] = parts[..] else { return Ok(()) };
            if epub && !progress.read {
                return Ok(());
            }
            let page = if progress.read { progress.pages } else { progress.page };
            let body = serde_json::json!({
                "chapterId": chapter, "volumeId": volume, "seriesId": series, "libraryId": library, "pageNum": page,
            });
            ("POST", format!("{}/api/Reader/progress", account.url), body)
        }
        _ => return Ok(()),
    };
    let answer = request(account, method, &url, Some(("application/json", body.to_string().as_bytes()))).await?;
    if answer.status >= 300 { Err(failed(&answer)) } else { Ok(()) }
}

thread_local! {
    /// Books turned pages in, sent once the reader rests
    static TURNED: RefCell<HashMap<PathBuf, Progress>> = RefCell::default();
}

/// Tells the server of the book at `path`, if it is on one, where it was
/// left; not for every page turned, but a few seconds after
pub fn left_at(path: &Path, progress: Progress) {
    if !is_remote(path) {
        return;
    }
    let waiting = TURNED.with_borrow_mut(|turned| {
        let waiting = !turned.is_empty();
        turned.insert(path.to_path_buf(), progress);
        waiting
    });
    if waiting {
        return;
    }
    glib::timeout_add_seconds_local_once(3, || {
        for (path, progress) in TURNED.take() {
            glib::spawn_future_local(async move {
                let Some((account, source)) = find(&path) else { return };
                // Tried again when the server is listed next
                if let Err(err) = send_progress(&account, &source, crate::book::is_epub(&path), progress).await {
                    tracing::warn!("Could not keep the page on the server: {err}");
                }
            });
        }
    });
}

/// Takes over where books and films were left on the server since, and sends
/// what was read here while it was away
pub(super) async fn merge_progress(account: &Account, photos: &[Photo]) {
    let dir = account.dir();
    let here = crate::comic::progress();
    let mut newer = Vec::new();
    for photo in photos {
        let path = dir.join(&photo.id).join(&photo.name);
        if let Some(there) = photo.reading {
            let epub = crate::book::is_epub(&path);
            let known = here.get(&path).copied();
            let read_at = known.map_or(0, |progress| progress.read_at);
            // A minute apart, clocks agree
            if there.at > read_at + 60 && (there.read || there.page > 0 && !epub) {
                newer.push((
                    path,
                    Progress {
                        page: if there.read { 0 } else { there.page },
                        pages: there.pages,
                        read: there.read,
                        read_at: there.at,
                        ..known.unwrap_or_default()
                    },
                ));
            } else if let Some(progress) = known
                && read_at > there.at + 60
                && (progress.read != there.read || !progress.read && progress.page != there.page)
                && let Err(err) = send_progress(account, &photo.source, epub, progress).await
            {
                tracing::warn!("Could not keep the page on the server: {err}");
            }
        }
    }
    if !newer.is_empty() {
        crate::comic::take_over(newer);
    }

    // Films: what changed on the server since it was listed last
    let file = dir.join("watched.tsv");
    let line = |photo: &Photo| photo.watched.map(|(seconds, watched)| format!("{}\t{seconds}\t{watched}", photo.id));
    let old = std::fs::read_to_string(&file).unwrap_or_default();
    let known: HashSet<&str> = old.lines().collect();
    let mut changed = Vec::new();
    let mut text = String::new();
    for photo in photos {
        let (Some(line), Some((seconds, watched))) = (line(photo), photo.watched) else { continue };
        if !known.contains(line.as_str()) && (seconds > 0 || watched || !old.is_empty()) {
            changed.push((dir.join(&photo.id).join(&photo.name), seconds as f64, watched));
        }
        text.push_str(&line);
        text.push('\n');
    }
    if !changed.is_empty() {
        crate::widgets::video_player::take_over(&changed);
    }
    if text != old {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(file, text);
    }
}
