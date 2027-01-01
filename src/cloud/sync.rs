// Copyright (c) 2026 Blick contributors
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Favourites, albums and deletions kept the same here and on Immich, and
//! the check that backups really arrived

use super::*;

/// Whether favourites on `service` are the same as here
fn keeps_favorites(service: Service) -> bool {
    matches!(service, Service::Immich | Service::Jellyfin)
}

async fn done(account: &Account, method: &str, url: &str, body: serde_json::Value) -> Result<serde_json::Value, String> {
    let answer = request(account, method, url, Some(("application/json", body.to_string().as_bytes()))).await?;
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    Ok(answer.json().unwrap_or_default())
}

// Favourites

fn favorites_path(account: &Account, name: &str) -> PathBuf {
    account.dir().join(format!("{name}.tsv"))
}

fn read_flags(path: &Path) -> HashMap<String, bool> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(id, flag)| (id.to_string(), flag == "1"))
        .collect()
}

fn write_flags(path: &Path, flags: &HashMap<String, bool>) {
    let text: String = flags.iter().map(|(id, flag)| format!("{id}\t{}\n", u8::from(*flag))).collect();
    let temp = path.with_extension("tsv.new");
    if std::fs::write(&temp, text).is_ok() {
        let _ = std::fs::rename(temp, path);
    }
}

/// Keeps which of `photos` are favourites on the server
pub(super) fn keep_server_favorites(account: &Account, photos: &[Photo]) {
    if !keeps_favorites(account.service) {
        return;
    }
    let flags = photos.iter().filter_map(|photo| Some((photo.id.clone(), photo.favorite?))).collect();
    write_flags(&favorites_path(account, "favorites-server"), &flags);
}

/// What to do about one photo that is a favourite `there` and `here`, when
/// `before` is how both were after the last time: the side that changed wins
#[derive(Debug, PartialEq)]
enum Step {
    Nothing,
    /// Change it here
    Here(bool),
    /// Change it on the server
    There(bool),
}

fn merge(before: Option<bool>, there: bool, here: bool) -> Step {
    if there == here {
        return Step::Nothing;
    }
    match before {
        // Never compared: a favourite on either side is one on both
        None if there => Step::Here(true),
        None => Step::There(true),
        Some(before) if before != there => Step::Here(there),
        Some(_) => Step::There(here),
    }
}

/// Makes the favourites the same on every server and here. `originals` maps
/// photos here to their copies in the cloud. Returns the cloud photos whose
/// favourite mark is to change here.
pub async fn sync_favorites(favorites: HashSet<PathBuf>, originals: Rc<HashMap<PathBuf, PathBuf>>) -> Vec<(PathBuf, bool)> {
    let mut changes = Vec::new();
    // The photo here each cloud photo is a copy of
    let copies: HashMap<&PathBuf, &PathBuf> = originals.iter().map(|(here, there)| (there, here)).collect();
    for account in accounts().into_iter().filter(|account| keeps_favorites(account.service)) {
        let mut server = read_flags(&favorites_path(&account, "favorites-server"));
        let mut before = read_flags(&favorites_path(&account, "favorites"));
        let mut send: HashMap<bool, Vec<String>> = HashMap::new();
        let names = photo_names(&account);
        for (id, there) in &server {
            let Some(name) = names.get(id) else { continue };
            let path = account.dir().join(id).join(name);
            let known = before.get(id).copied();
            // Marked itself, or as the photo here it is a copy of, which may
            // have been a favourite before it was sent
            let marked = favorites.contains(&path);
            let here = marked || copies.get(&path).is_some_and(|original| favorites.contains(*original));
            let step = merge(known, *there, here);
            // The copy is marked too, so it stays one without the photo here
            if here && !marked && step != Step::Here(false) {
                changes.push((path.clone(), true));
            }
            match step {
                Step::Nothing => {
                    before.insert(id.clone(), here);
                }
                Step::Here(favorite) => {
                    before.insert(id.clone(), favorite);
                    changes.push((path, favorite));
                }
                Step::There(favorite) => send.entry(favorite).or_default().push(id.clone()),
            }
        }
        for (favorite, ids) in send {
            for ids in ids.chunks(500) {
                match send_favorites(&account, ids, favorite).await {
                    Ok(()) => {
                        for id in ids {
                            before.insert(id.clone(), favorite);
                            server.insert(id.clone(), favorite);
                        }
                    }
                    // Still different from before: tried again next time
                    Err(err) => tracing::warn!("Could not change favorites on {}: {err}", account.title()),
                }
            }
        }
        before.retain(|id, _| server.contains_key(id));
        write_flags(&favorites_path(&account, "favorites"), &before);
        write_flags(&favorites_path(&account, "favorites-server"), &server);
    }
    changes
}

async fn send_favorites(account: &Account, ids: &[String], favorite: bool) -> Result<(), String> {
    if account.service == Service::Immich {
        let body = serde_json::json!({ "ids": ids, "isFavorite": favorite });
        return done(account, "PUT", &format!("{}/api/assets", account.url), body).await.map(|_| ());
    }
    let user = login(account).await?.user;
    for id in ids {
        let url = format!("{}/UserFavoriteItems/{id}?userId={user}", account.url);
        done(account, if favorite { "POST" } else { "DELETE" }, &url, serde_json::json!({})).await?;
    }
    Ok(())
}

/// The file name of each of the account's photos, by id
fn photo_names(account: &Account) -> HashMap<String, String> {
    std::fs::read_to_string(index_path(account))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            Some((parts.next()?.to_string(), parts.next()?.to_string()))
        })
        .collect()
}

// Albums

/// An album on a server
#[derive(Debug, Clone, PartialEq)]
pub struct Album {
    pub account: Account,
    pub id: String,
    pub name: String,
    /// The folders of its photos, as [`person_photos`] gives them
    pub photos: HashSet<PathBuf>,
}

impl Album {
    /// The same between runs
    pub fn key(&self) -> String {
        format!("{}/{}", self.account.id, self.id)
    }
}

fn albums_path(account: &Account) -> PathBuf {
    account.dir().join("albums.tsv")
}

/// The accounts whose albums show here and can be changed
pub fn album_accounts() -> Vec<Account> {
    accounts().into_iter().filter(|account| account.service == Service::Immich).collect()
}

/// The albums on the servers, as they were listed last
pub fn albums() -> Vec<Album> {
    let mut all = Vec::new();
    for account in album_accounts() {
        let dir = account.dir();
        let text = std::fs::read_to_string(albums_path(&account)).unwrap_or_default();
        for line in text.lines() {
            let mut parts = line.split('\t');
            let (Some(id), Some(name)) = (parts.next(), parts.next()) else { continue };
            all.push(Album {
                account: account.clone(),
                id: id.to_string(),
                name: name.to_string(),
                photos: parts.next().unwrap_or_default().split(',').filter(|id| !id.is_empty()).map(|id| dir.join(id)).collect(),
            });
        }
    }
    all
}

/// Lists the account's albums again; true when any changed
pub(super) async fn list_albums(account: &Account) -> Result<bool, String> {
    if account.service != Service::Immich {
        return Ok(false);
    }
    let answer = request(account, "GET", &format!("{}/api/albums", account.url), None).await?;
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    let list = answer.json()?;
    let mut text = String::new();
    for album in list.as_array().ok_or("Unexpected answer")? {
        let (Some(id), Some(name)) = (album["id"].as_str(), album["albumName"].as_str()) else { continue };
        let mut ids = Vec::new();
        let mut page = Some(1);
        while let Some(number) = page {
            let body = serde_json::json!({ "albumIds": [id], "page": number, "size": 1000 });
            let json = done(account, "POST", &format!("{}/api/search/metadata", account.url), body).await?;
            ids.extend(immich_ids(&json));
            page = json["assets"]["nextPage"].as_str().and_then(|next| next.parse().ok()).filter(|next| *next > number);
        }
        ids.retain(|id| safe_id(id) && !id.contains(','));
        ids.sort();
        text.push_str(&format!("{id}\t{}\t{}\n", name.replace(['\t', '\n', '\r'], " "), ids.join(",")));
    }
    let path = albums_path(account);
    if std::fs::read_to_string(&path).unwrap_or_default() == text {
        return Ok(false);
    }
    let _ = std::fs::create_dir_all(account.dir());
    std::fs::write(path, text).map_err(|err| err.to_string())?;
    Ok(true)
}

/// The ids on `account`'s server of `paths`: photos there, and photos here,
/// which are sent first when the server lacks them
async fn server_ids(account: &Account, paths: &[PathBuf]) -> Result<Vec<String>, String> {
    let dir = account.dir();
    let mut ids = Vec::new();
    let mut here = Vec::new();
    for path in paths {
        if let Some(id) = path.strip_prefix(&dir).ok().and_then(|rest| rest.iter().next()) {
            ids.push(id.to_string_lossy().into_owned());
        } else if !is_remote(path) {
            here.push(path.clone());
        }
    }
    let known = immich_known(account, &here).await?;
    let mut sent = Vec::new();
    for path in here {
        match known.get(&path) {
            Some(id) => ids.push(id.clone()),
            None => {
                send_upload(account, &path, None).await?;
                sent.push(path);
            }
        }
    }
    ids.extend(immich_known(account, &sent).await?.into_values());
    Ok(ids)
}

/// Adds the photos at `paths` to the album `id`
pub async fn add_to_album(account: &Account, id: &str, paths: &[PathBuf]) -> Result<usize, String> {
    let ids = server_ids(account, paths).await?;
    if ids.is_empty() {
        return Ok(0);
    }
    let url = format!("{}/api/albums/{id}/assets", account.url);
    done(account, "PUT", &url, serde_json::json!({ "ids": ids })).await?;
    list_albums(account).await?;
    refresh();
    Ok(ids.len())
}

pub async fn create_album(account: &Account, name: &str, paths: &[PathBuf]) -> Result<(), String> {
    let ids = server_ids(account, paths).await?;
    let body = serde_json::json!({ "albumName": name, "assetIds": ids });
    done(account, "POST", &format!("{}/api/albums", account.url), body).await?;
    list_albums(account).await?;
    refresh();
    Ok(())
}

/// Takes photos out of an album; they stay on the server
pub async fn remove_from_album(album: &Album, paths: &[PathBuf]) -> Result<(), String> {
    let ids = server_ids(&album.account, paths).await?;
    let url = format!("{}/api/albums/{}/assets", album.account.url, album.id);
    done(&album.account, "DELETE", &url, serde_json::json!({ "ids": ids })).await?;
    list_albums(&album.account).await?;
    Ok(())
}

pub async fn rename_album(album: &Album, name: &str) -> Result<(), String> {
    let url = format!("{}/api/albums/{}", album.account.url, album.id);
    done(&album.account, "PATCH", &url, serde_json::json!({ "albumName": name })).await?;
    list_albums(&album.account).await?;
    Ok(())
}

/// Deletes the album; its photos stay on the server
pub async fn delete_album(album: &Album) -> Result<(), String> {
    let answer =
        request(&album.account, "DELETE", &format!("{}/api/albums/{}", album.account.url, album.id), None).await?;
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    list_albums(&album.account).await?;
    Ok(())
}

// Deleting

/// Whether photos at `path` can be moved to their server's trash from here
pub fn can_trash(path: &Path) -> bool {
    find(path).is_some_and(|(account, _)| account.service == Service::Immich)
}

/// Moves the cloud photos `paths` to their server's trash, from which the
/// server lets them be restored; how many were
pub async fn trash(paths: &[PathBuf]) -> Result<usize, String> {
    let mut count = 0;
    for account in album_accounts() {
        let ids: Vec<String> = paths
            .iter()
            .filter_map(|path| path.strip_prefix(account.dir()).ok()?.iter().next().map(|id| id.to_string_lossy().into_owned()))
            .collect();
        for ids in ids.chunks(500) {
            // Never deleted for good
            let body = serde_json::json!({ "ids": ids, "force": false });
            done(&account, "DELETE", &format!("{}/api/assets", account.url), body).await?;
            count += ids.len();
        }
    }
    Ok(count)
}

// Checking backups

/// Which of the files `paths` the Immich server has, by their content, and
/// its id of each; those in its trash count as missing
async fn immich_known(account: &Account, paths: &[PathBuf]) -> Result<HashMap<PathBuf, String>, String> {
    let mut known = HashMap::new();
    for chunk in paths.chunks(200) {
        let files = chunk.to_vec();
        let sums: Vec<(PathBuf, String)> = gio::spawn_blocking(move || {
            files
                .into_iter()
                .filter_map(|path| checksum_file(&path, glib::ChecksumType::Sha1).ok().map(|sum| (path, sum)))
                .collect()
        })
        .await
        .unwrap_or_default();
        let assets: Vec<_> = sums
            .iter()
            .enumerate()
            .map(|(number, (_, sum))| serde_json::json!({ "id": number.to_string(), "checksum": sum }))
            .collect();
        let url = format!("{}/api/assets/bulk-upload-check", account.url);
        let json = done(account, "POST", &url, serde_json::json!({ "assets": assets })).await?;
        for result in json["results"].as_array().ok_or("Unexpected answer")? {
            let number: Option<usize> = result["id"].as_str().and_then(|id| id.parse().ok());
            if let (Some((path, _)), Some(id)) = (number.and_then(|number| sums.get(number)), result["assetId"].as_str())
                && result["isTrashed"].as_bool() != Some(true)
            {
                known.insert(path.clone(), id.to_string());
            }
        }
    }
    Ok(known)
}

/// What [`check_backup`] found
#[derive(Debug, Default, Clone)]
pub struct Checked {
    /// On the server
    pub safe: Vec<PathBuf>,
    /// Sent once, but not there now
    pub missing: Vec<PathBuf>,
    /// All of `safe` were compared by content, not only by name and size:
    /// without that no file here is given up
    pub by_content: bool,
}

/// Asks `account`'s server for every file of `paths` that was sent to it
pub async fn check_backup(account: &Account, paths: Vec<PathBuf>) -> Result<Checked, String> {
    let sent = uploaded(&account.id);
    let paths: Vec<PathBuf> = paths.into_iter().filter(|path| sent.contains_key(path) && path.is_file()).collect();
    // Those whose content was compared, not only their name and size
    let mut compared: HashSet<PathBuf> = HashSet::new();
    let here: HashSet<PathBuf> = match account.service {
        Service::Immich => {
            compared = immich_known(account, &paths).await?.into_keys().collect();
            compared.clone()
        }
        Service::S3 => {
            let objects = files::s3_objects(account, &format!("{UPLOAD_FOLDER}/"), false).await?;
            let paths = paths.clone();
            let (same, named) = gio::spawn_blocking(move || {
                let sums: HashSet<&str> = objects.iter().map(|object| object.etag.as_str()).collect();
                let (same, others): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|path| {
                    checksum_file(path, glib::ChecksumType::Md5).is_ok_and(|sum| sums.contains(sum.as_str()))
                });
                let named: Vec<PathBuf> = others
                    .into_iter()
                    .filter(|path| {
                        file_facts(path).is_ok_and(|(name, size, _)| {
                            objects.iter().any(|object| object.size == size && object.is_called(&name))
                        })
                    })
                    .collect();
                (same, named)
            })
            .await
            .unwrap_or_default();
            compared = same.into_iter().collect();
            compared.iter().cloned().chain(named).collect()
        }
        Service::Nextcloud | Service::WebDav => {
            let folder = upload_folder(account);
            let folder = folder.strip_prefix(&origin(&account.url)).unwrap_or(&folder);
            let there: HashSet<(String, u64)> = files::folder(account, &format!("{folder}/"))
                .await?
                .into_iter()
                .filter_map(|entry| Some((entry.name, entry.size?)))
                .collect();
            let there = |path: &PathBuf| {
                file_facts(path).is_ok_and(|(name, size, _)| {
                    (1..20).any(|number| there.contains(&(files::numbered(&name, number), size)))
                })
            };
            paths.iter().filter(|path| there(path)).cloned().collect()
        }
        _ => return Err("Backups to this service cannot be checked yet".into()),
    };
    let (safe, missing): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|path| here.contains(path));
    let by_content = !safe.is_empty() && safe.iter().all(|path| compared.contains(path));
    Ok(Checked { safe, missing, by_content })
}

/// Forgets that `paths` were sent to `account`, so the next backup sends
/// them again
pub fn send_again(account: &Account, paths: &[PathBuf]) {
    let gone: HashSet<String> = paths.iter().map(|path| path.to_string_lossy().replace(['\t', '\n', '\r'], " ")).collect();
    let file = backed_up_path(account);
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let kept: String = text
        .lines()
        .filter(|line| !gone.contains(line.split('\t').next().unwrap_or_default()))
        .map(|line| format!("{line}\n"))
        .collect();
    let temp = file.with_extension("tsv.new");
    if std::fs::write(&temp, kept).is_ok() {
        let _ = std::fs::rename(temp, file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_side_that_changed_wins() {
        assert_eq!(merge(None, true, false), Step::Here(true));
        assert_eq!(merge(None, false, true), Step::There(true));
        assert_eq!(merge(Some(true), false, true), Step::Here(false));
        assert_eq!(merge(Some(true), true, false), Step::There(false));
        assert_eq!(merge(Some(false), true, false), Step::Here(true));
        assert_eq!(merge(Some(false), false, true), Step::There(true));
        assert_eq!(merge(Some(false), true, true), Step::Nothing);
    }
}
