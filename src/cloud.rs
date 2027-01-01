// Copyright (c) 2026 Blick contributors
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Photos kept in Immich, Nextcloud, PhotoPrism, Ente or plain storage, films
//! in Jellyfin and comics in Komga or Kavita, shown in the library
//!
//! Each account's photos are listed in an index. A photo's place is
//! `<data>/blick/cloud/<account>/<photo id>/<file name>`, a file that only
//! exists once it is downloaded: when it is opened, or for every photo when
//! copies are kept. Until then the library shows the server's own preview.
//! Passwords are kept in the keyring.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::{gio, glib, glib::translate::IntoGlib, prelude::*};
use soup::prelude::*;

use crate::config;
use crate::library::Item;

mod files;
mod media;
mod sync;
mod trust;

pub use media::*;
pub use sync::*;
pub use trust::{BrowserLogin, Untrusted, certificate_file, nextcloud_browser, nextcloud_browser_finish, take_refused, trust};

/// Downloaded photos kept when copies are not, before the oldest go
const CACHE_LIMIT: u64 = 2 << 30;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Service {
    Immich,
    Nextcloud,
    PhotoPrism,
    Ente,
    Dropbox,
    WebDav,
    S3,
    Jellyfin,
    Komga,
    Kavita,
}

impl Service {
    pub const ALL: [Service; 10] = [
        Service::Immich,
        Service::Nextcloud,
        Service::PhotoPrism,
        Service::Ente,
        Service::Dropbox,
        Service::WebDav,
        Service::S3,
        Service::Jellyfin,
        Service::Komga,
        Service::Kavita,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Service::Immich => "Immich",
            Service::Nextcloud => "Nextcloud",
            Service::PhotoPrism => "PhotoPrism",
            Service::Ente => "Ente",
            Service::Dropbox => "Dropbox",
            Service::WebDav => "WebDAV",
            Service::S3 => "S3",
            Service::Jellyfin => "Jellyfin",
            Service::Komga => "Komga",
            Service::Kavita => "Kavita",
        }
    }

    /// The service's logo, as a symbolic icon
    pub fn icon(self) -> &'static str {
        match self {
            Service::Immich => "glance-immich-symbolic",
            Service::Nextcloud => "glance-nextcloud-symbolic",
            Service::PhotoPrism => "glance-photoprism-symbolic",
            Service::Ente => "glance-ente-symbolic",
            Service::Dropbox => "glance-dropbox-symbolic",
            Service::WebDav => "glance-server-symbolic",
            Service::S3 => "glance-bucket-symbolic",
            Service::Jellyfin => "glance-jellyfin-symbolic",
            Service::Komga => "glance-komga-symbolic",
            Service::Kavita => "glance-kavita-symbolic",
        }
    }

    /// Whether it keeps photos, not only films or books
    pub fn has_photos(self) -> bool {
        !matches!(self, Service::Jellyfin | Service::Komga | Service::Kavita)
    }

    /// Whether it can be asked which files of a backup it has
    pub fn checks_backup(self) -> bool {
        matches!(self, Service::Immich | Service::Nextcloud | Service::WebDav | Service::S3)
    }

    fn key(self) -> &'static str {
        match self {
            Service::Immich => "immich",
            Service::Nextcloud => "nextcloud",
            Service::PhotoPrism => "photoprism",
            Service::Ente => "ente",
            Service::Dropbox => "dropbox",
            Service::WebDav => "webdav",
            Service::S3 => "s3",
            Service::Jellyfin => "jellyfin",
            Service::Komga => "komga",
            Service::Kavita => "kavita",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|service| service.key() == key)
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Account {
    pub id: String,
    pub service: Service,
    /// The server's address, without a slash at the end
    pub url: String,
    pub user: String,
}

impl Account {
    fn new(service: Service, url: &str, user: &str) -> Self {
        let mut url = url.trim().trim_end_matches('/').to_string();
        if !url.contains("://") {
            url = format!("https://{url}");
        }
        Self { id: glib::uuid_string_random().to_string(), service, url, user: user.trim().to_string() }
    }

    /// Shown in Preferences: the user at the server
    pub fn title(&self) -> String {
        let host = glib::Uri::parse(&self.url, glib::UriFlags::NONE)
            .ok()
            .and_then(|uri| uri.host())
            .map_or_else(|| self.url.clone(), |host| host.to_string());
        if self.user.is_empty() { host } else { format!("{} – {host}", self.user) }
    }

    /// Named in menus: the service, and who when there are more of it
    pub fn label(&self) -> String {
        let alike = accounts().iter().filter(|other| other.service == self.service).count();
        if alike > 1 {
            format!("{} ({})", self.service.name(), self.title())
        } else {
            self.service.name().to_string()
        }
    }

    pub fn dir(&self) -> PathBuf {
        root().join(&self.id)
    }
}

/// Where cloud photos are placed
pub fn root() -> PathBuf {
    ROOT.clone()
}

/// The folder of cloud photos, worked out once: it is asked about every
/// photo, many times over
static ROOT: std::sync::LazyLock<PathBuf> =
    std::sync::LazyLock::new(|| glib::user_data_dir().join("blick").join("cloud"));

/// Whether `path` is a cloud photo
pub fn is_remote(path: &Path) -> bool {
    path.starts_with(&*ROOT)
}

/// Whether `path` is a cloud photo not downloaded yet
pub fn is_missing(path: &Path) -> bool {
    is_remote(path) && !path.exists()
}

fn accounts_path() -> PathBuf {
    glib::user_config_dir().join("blick").join("cloud-accounts.tsv")
}

/// The accounts signed in to
pub fn accounts() -> Vec<Account> {
    let Ok(text) = std::fs::read_to_string(accounts_path()) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            Some(Account {
                id: parts.next()?.to_string(),
                service: Service::from_key(parts.next()?)?,
                url: parts.next()?.to_string(),
                user: parts.next().unwrap_or_default().to_string(),
            })
        })
        .collect()
}

fn save_accounts(accounts: &[Account]) {
    let path = accounts_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text: String = accounts
        .iter()
        .map(|account| {
            format!("{}\t{}\t{}\t{}\n", account.id, account.service.key(), account.url, account.user)
        })
        .collect();
    let _ = std::fs::write(path, text);
}

fn keep_copies() -> bool {
    gio::Settings::new(config::APP_ID).boolean("cloud-keep-copies")
}

// Keyring

#[cfg(target_os = "linux")]
fn attributes(id: &str) -> HashMap<&str, &str> {
    HashMap::from([("application", config::APP_ID), ("account", id)])
}

#[cfg(target_os = "linux")]
async fn store_secret(account: &Account, secret: &str) -> Result<(), String> {
    let refused = |err: oo7::Error| {
        tracing::warn!("Keyring: {err}");
        "Could not keep the password in the keyring".to_string()
    };
    let keyring = oo7::Keyring::new().await.map_err(refused)?;
    let label = format!("Blick: {} {}", account.service.name(), account.title());
    keyring
        .create_item(&label, &attributes(&account.id), secret.as_bytes(), true)
        .await
        .map_err(refused)
}

#[cfg(target_os = "linux")]
async fn secret(account: &Account) -> Result<String, String> {
    let keyring = oo7::Keyring::new().await.map_err(|err| err.to_string())?;
    let items = keyring.search_items(&attributes(&account.id)).await.map_err(|err| err.to_string())?;
    let item = items.first().ok_or_else(|| "No password in the keyring".to_string())?;
    let secret = item.secret().await.map_err(|err| err.to_string())?;
    Ok(String::from_utf8_lossy(secret.as_bytes()).into_owned())
}

#[cfg(target_os = "linux")]
async fn forget_secret(account: &Account) {
    if let Ok(keyring) = oo7::Keyring::new().await {
        let _ = keyring.delete(&attributes(&account.id)).await;
    }
}

/// The account's password entry in the Windows Credential Manager
#[cfg(windows)]
fn credential(account: &Account) -> Result<keyring::Entry, String> {
    keyring::Entry::new(config::APP_ID, &account.id).map_err(|err| err.to_string())
}

#[cfg(windows)]
async fn store_secret(account: &Account, secret: &str) -> Result<(), String> {
    credential(account)?.set_password(secret).map_err(|err| {
        tracing::warn!("Credential Manager: {err}");
        "Could not keep the password in the Credential Manager".to_string()
    })
}

#[cfg(windows)]
async fn secret(account: &Account) -> Result<String, String> {
    credential(account)?.get_password().map_err(|err| err.to_string())
}

#[cfg(windows)]
async fn forget_secret(account: &Account) {
    if let Ok(entry) = credential(account) {
        let _ = entry.delete_credential();
    }
}

// Network

/// How requests to an account sign in
#[derive(Clone, Default, PartialEq)]
struct Login {
    headers: Vec<(String, String)>,
    /// PhotoPrism's tokens for downloads and previews
    download: String,
    preview: String,
    /// PhotoPrism's id of the user, for uploads
    user: String,
}

thread_local! {
    // A server that stops answering is given up on, and a large upload
    // leaves room for the previews on screen
    static SESSION: soup::Session = soup::Session::builder()
        .user_agent(format!("Blick/{}", config::VERSION))
        .timeout(300)
        .max_conns(16)
        .max_conns_per_host(6)
        .build();
    static LOGINS: RefCell<HashMap<String, Login>> = RefCell::default();
    /// Sign-ins under way, by account, and who waits for each
    static SIGNING_IN: RefCell<HashMap<String, Vec<async_channel::Sender<Result<Login, String>>>>> =
        RefCell::default();
    /// Each account's photos, by id: where to download them from
    static SOURCES: RefCell<HashMap<String, HashMap<String, String>>> = RefCell::default();
    /// Downloads under way, and who waits for each
    static FETCHING: RefCell<HashMap<PathBuf, Vec<async_channel::Sender<Result<(), String>>>>> =
        RefCell::default();
    static COPYING: Cell<bool> = const { Cell::new(false) };
    static LISTENERS: RefCell<Vec<Listener>> = RefCell::default();
    /// Each Ente account's keys, from the keyring
    static ENTE_KEYS: RefCell<HashMap<String, EnteKeys>> = RefCell::default();
    static LAST_SYNC: Cell<Option<std::time::Instant>> = const { Cell::new(None) };
    /// Each Ente account's album for uploads
    static ENTE_ALBUMS: RefCell<HashMap<String, EnteAlbum>> = RefCell::default();
    static BACKUP: RefCell<Backup> = RefCell::default();
    static BACKUP_LISTENERS: RefCell<Vec<Listener>> = RefCell::default();
    /// Files being sent now, with the account
    static SENDING: RefCell<HashSet<(String, PathBuf)>> = RefCell::default();
    /// Asked to back up while a backup ran: the files to look at after
    static BACKUP_AGAIN: RefCell<Option<Vec<(PathBuf, Option<PathBuf>)>>> = RefCell::default();
    /// Whether another try is planned, as the last one could not finish
    static BACKUP_LATER: Cell<bool> = const { Cell::new(false) };
}

/// Called on a change, until it says to stop: whoever listened is gone
type Listener = Rc<dyn Fn() -> glib::ControlFlow>;

/// Tells every one of `listeners`, which may add more meanwhile
fn tell(listeners: &'static std::thread::LocalKey<RefCell<Vec<Listener>>>) {
    let all = listeners.with_borrow(Clone::clone);
    let gone: Vec<Listener> = all.into_iter().filter(|listener| listener().is_break()).collect();
    if !gone.is_empty() {
        listeners.with_borrow_mut(|all| all.retain(|one| !gone.iter().any(|other| Rc::ptr_eq(one, other))));
    }
}

fn session() -> soup::Session {
    SESSION.with(Clone::clone)
}

struct Answer {
    status: u32,
    body: glib::Bytes,
}

impl Answer {
    fn json(&self) -> Result<serde_json::Value, String> {
        serde_json::from_slice(&self.body).map_err(|err| format!("Unexpected answer: {err}"))
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

async fn send(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<(&str, &[u8])>,
) -> Result<Answer, String> {
    let message = trust::message(method, url)?;
    if let Some(request) = message.request_headers() {
        for (name, value) in headers {
            request.replace(name, value);
        }
    }
    if let Some((kind, bytes)) = body {
        message.set_request_body_from_bytes(Some(kind), Some(&glib::Bytes::from(bytes)));
    }
    let body = session()
        .send_and_read_future(&message, glib::Priority::DEFAULT)
        .await
        .map_err(|err| err.to_string())?;
    Ok(Answer { status: message.status().into_glib() as u32, body })
}

fn failed(answer: &Answer) -> String {
    match answer.status {
        401 | 403 => "The server did not accept the sign-in".to_string(),
        404 => "The server does not have this".to_string(),
        status => format!("The server answered {status}"),
    }
}

async fn sign_in(account: &Account, secret: &str) -> Result<Login, String> {
    let url = &account.url;
    match account.service {
        // The keys and token kept at sign-in
        Service::Ente => {
            let keys = EnteKeys::from_json(secret).ok_or("Sign in to Ente again")?;
            let token = keys.token.clone();
            ENTE_KEYS.with_borrow_mut(|all| all.insert(account.id.clone(), keys));
            Ok(Login { headers: ente_headers(&token), ..Login::default() })
        }
        // A short-lived token from the lasting one
        Service::Dropbox => {
            let token = dropbox_token(&[("grant_type", "refresh_token"), ("refresh_token", secret)]).await?;
            Ok(Login { headers: vec![("Authorization".into(), format!("Bearer {}", token.0))], ..Login::default() })
        }
        // An API key, or an email and password
        Service::Immich if account.user.is_empty() => Ok(Login {
            headers: vec![("x-api-key".into(), secret.into())],
            ..Login::default()
        }),
        Service::Immich => {
            let body = serde_json::json!({ "email": account.user, "password": secret }).to_string();
            let answer = send(
                "POST",
                &format!("{url}/api/auth/login"),
                &[],
                Some(("application/json", body.as_bytes())),
            )
            .await?;
            if answer.status >= 300 {
                return Err(failed(&answer));
            }
            let token = answer.json()?["accessToken"].as_str().unwrap_or_default().to_string();
            Ok(Login { headers: vec![("Authorization".into(), format!("Bearer {token}"))], ..Login::default() })
        }
        Service::Jellyfin => media::jellyfin_sign_in(account, secret).await,
        Service::Kavita => media::kavita_sign_in(account, secret).await,
        Service::Komga if account.user.is_empty() => Ok(Login {
            headers: vec![("X-API-Key".into(), secret.into())],
            ..Login::default()
        }),
        // Each request is signed with the secret key
        Service::S3 => Ok(Login { download: secret.to_string(), ..Login::default() }),
        Service::Nextcloud | Service::WebDav | Service::Komga => {
            let basic = glib::base64_encode(format!("{}:{secret}", account.user).as_bytes());
            Ok(Login { headers: vec![("Authorization".into(), format!("Basic {basic}"))], ..Login::default() })
        }
        // A server open to all needs no sign-in
        Service::PhotoPrism if account.user.is_empty() => {
            let answer = send("GET", &format!("{url}/api/v1/config"), &[], None).await?;
            if answer.status >= 300 {
                return Err(failed(&answer));
            }
            let config = answer.json()?;
            Ok(Login {
                headers: Vec::new(),
                download: config["downloadToken"].as_str().unwrap_or("public").to_string(),
                preview: config["previewToken"].as_str().unwrap_or("public").to_string(),
                user: String::new(),
            })
        }
        Service::PhotoPrism => {
            let body = serde_json::json!({ "username": account.user, "password": secret }).to_string();
            let answer = send(
                "POST",
                &format!("{url}/api/v1/session"),
                &[],
                Some(("application/json", body.as_bytes())),
            )
            .await?;
            if answer.status >= 300 {
                return Err(failed(&answer));
            }
            let json = answer.json()?;
            let token = json["access_token"].as_str().or(json["id"].as_str()).unwrap_or_default();
            Ok(Login {
                headers: vec![
                    ("Authorization".into(), format!("Bearer {token}")),
                    ("X-Auth-Token".into(), token.to_string()),
                ],
                download: json["config"]["downloadToken"].as_str().unwrap_or_default().to_string(),
                preview: json["config"]["previewToken"].as_str().unwrap_or_default().to_string(),
                user: json["user"]["UID"].as_str().unwrap_or_default().to_string(),
            })
        }
    }
}

/// The account's sign-in, made once per run, also when many previews ask
/// for it together
async fn login(account: &Account) -> Result<Login, String> {
    if let Some(login) = LOGINS.with_borrow(|logins| logins.get(&account.id).cloned()) {
        return Ok(login);
    }
    let (sender, receiver) = async_channel::bounded(1);
    let first = SIGNING_IN.with_borrow_mut(|waiting| {
        let waiting = waiting.entry(account.id.clone()).or_default();
        waiting.push(sender);
        waiting.len() == 1
    });
    if first {
        let account = account.clone();
        // On its own, so it ends also when who asked first no longer waits
        glib::spawn_future_local(async move {
            let result = new_login(&account).await;
            if let Ok(login) = &result {
                LOGINS.with_borrow_mut(|logins| logins.insert(account.id.clone(), login.clone()));
            }
            for sender in SIGNING_IN.with_borrow_mut(|waiting| waiting.remove(&account.id)).unwrap_or_default() {
                let _ = sender.try_send(result.clone());
            }
        });
    }
    receiver.recv().await.unwrap_or_else(|_| Err("Signing in stopped".into()))
}

async fn new_login(account: &Account) -> Result<Login, String> {
    let secret = if account.service == Service::PhotoPrism && account.user.is_empty() {
        String::new()
    } else {
        secret(account).await?
    };
    sign_in(account, &secret).await
}

/// Forgets `used`, a sign-in the server no longer takes, unless a newer one
/// was made meanwhile
fn forget_login(account: &Account, used: &Login) {
    LOGINS.with_borrow_mut(|logins| {
        if logins.get(&account.id) == Some(used) {
            logins.remove(&account.id);
        }
    });
}

/// Whether signing in to `account` again may help after `status`:
/// PhotoPrism answers 403 to an old download token
fn signed_out(account: &Account, status: u32) -> bool {
    match account.service {
        Service::Immich | Service::Dropbox | Service::Jellyfin | Service::Kavita => status == 401,
        Service::PhotoPrism => status == 401 || status == 403,
        Service::Nextcloud | Service::Ente | Service::WebDav | Service::S3 | Service::Komga => false,
    }
}

/// A request signed in to `account`, signing in again once if the server
/// no longer knows the session
async fn request(account: &Account, method: &str, url: &str, body: Option<(&str, &[u8])>) -> Result<Answer, String> {
    let used = login(account).await?;
    let answer = send(method, url, &used.headers, body).await?;
    if signed_out(account, answer.status) {
        forget_login(account, &used);
        let new = login(account).await?;
        // The tokens in the address are those of the sign-in too
        return send(method, &with_new_tokens(url, &used, &new), &new.headers, body).await;
    }
    Ok(answer)
}

/// `url` with PhotoPrism's tokens of the sign-in `new` in place of `used`'s
fn with_new_tokens(url: &str, used: &Login, new: &Login) -> String {
    let mut url = url.to_string();
    for (old, new) in [(&used.download, &new.download), (&used.preview, &new.preview)] {
        if !old.is_empty() && old != new {
            url = url.replace(&format!("?t={old}"), &format!("?t={new}")).replace(&format!("/{old}/"), &format!("/{new}/"));
        }
    }
    url
}

// Listing

/// Where a book was left, as its server says
#[derive(Debug, Clone, Copy, Default)]
struct Reading {
    page: usize,
    pages: usize,
    read: bool,
    /// When it was last read, in seconds since 1970
    at: i64,
}

/// A photo as the server lists it
#[derive(Default)]
struct Photo {
    id: String,
    name: String,
    /// Where the original is downloaded from
    source: String,
    /// When it was taken, in seconds since 1970 in local time
    date: i64,
    video: bool,
    /// A Live Photo, with its video beside it once downloaded
    live: bool,
    size: Option<(u32, u32)>,
    duration: Option<u32>,
    location: Option<(f64, f64)>,
    modified: i64,
    /// Whether it is a favourite there, on services that know
    favorite: Option<bool>,
    /// A book's series, and its place in it
    series: Option<(String, f64)>,
    reading: Option<Reading>,
    /// How far a film was watched, in seconds, and whether to the end
    watched: Option<(i64, bool)>,
}

/// Seconds since 1970 of an ISO 8601 time, read as it is written
fn iso_seconds(text: &str) -> Option<i64> {
    let text = text.get(..19)?;
    chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S")
        .ok()
        .map(|date| date.and_utc().timestamp())
}

/// `seconds` since 1970 as the local time it was here
fn local_seconds(seconds: i64) -> i64 {
    glib::DateTime::from_unix_local(seconds)
        .map_or(seconds, |date| seconds + date.utc_offset().as_seconds())
}

fn location(lat: &serde_json::Value, lon: &serde_json::Value) -> Option<(f64, f64)> {
    let (lat, lon) = (lat.as_f64()?, lon.as_f64()?);
    (lat != 0. || lon != 0.).then_some((lat, lon))
}

fn dimensions(width: &serde_json::Value, height: &serde_json::Value) -> Option<(u32, u32)> {
    let width = width.as_u64().or_else(|| width.as_f64().map(|x| x as u64))?;
    let height = height.as_u64().or_else(|| height.as_f64().map(|x| x as u64))?;
    let (width, height) = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
    (width > 0 && height > 0).then_some((width, height))
}

/// A safe file name from the server's
fn file_name(name: &str, id: &str) -> String {
    let name = name.rsplit('/').next().unwrap_or_default().replace(['\t', '\n', '\r', '\0', '\\'], "_");
    if name.is_empty() || name.starts_with('.') {
        return format!("{id}.jpg");
    }
    // File systems take 255 bytes; the extension stays
    if name.len() > 200 {
        let extension = name.rsplit_once('.').map(|(_, ext)| ext).filter(|ext| ext.len() <= 10).unwrap_or("jpg");
        return format!("{id}.{extension}");
    }
    name
}

/// Whether a photo's `id` from a server is a plain name, as it names a
/// folder here: never one that leads out of the account's own
fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 200 && !id.starts_with('.') && !id.contains(['/', '\\', '\t', '\n', '\r', '\0'])
}

async fn list(account: &Account) -> Result<Vec<Photo>, String> {
    let mut photos = match account.service {
        Service::Immich => list_immich(account).await,
        Service::Nextcloud => list_nextcloud(account).await,
        Service::PhotoPrism => list_photoprism(account).await,
        Service::Ente => list_ente(account).await,
        Service::Dropbox => list_dropbox(account).await,
        Service::WebDav => files::list_webdav(account).await,
        Service::S3 => files::list_s3(account).await,
        Service::Jellyfin => media::list_jellyfin(account).await,
        Service::Komga => media::list_komga(account).await,
        Service::Kavita => media::list_kavita(account).await,
    }?;
    photos.retain(|photo| safe_id(&photo.id) && !photo.source.contains(['\t', '\n', '\r']));
    // Always in the same order, so an unchanged list is seen as such
    photos.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(photos)
}

async fn list_immich(account: &Account) -> Result<Vec<Photo>, String> {
    let mut photos = Vec::new();
    let mut page = 1;
    loop {
        let body = serde_json::json!({ "page": page, "size": 1000, "withExif": true }).to_string();
        let answer = request(
            account,
            "POST",
            &format!("{}/api/search/metadata", account.url),
            Some(("application/json", body.as_bytes())),
        )
        .await?;
        if answer.status >= 300 {
            return Err(failed(&answer));
        }
        let json = answer.json()?;
        let assets = &json["assets"];
        // Something else than a list, which would empty the library
        let items = assets["items"].as_array().ok_or("Unexpected answer")?;
        for asset in items {
            if asset["isTrashed"].as_bool() == Some(true) || asset["visibility"].as_str() == Some("hidden") {
                continue;
            }
            let Some(id) = asset["id"].as_str() else {
                continue;
            };
            let exif = &asset["exifInfo"];
            // Older servers only have the size before turning
            let size = dimensions(&asset["width"], &asset["height"]).or_else(|| {
                let (width, height) = dimensions(&exif["exifImageWidth"], &exif["exifImageHeight"])?;
                let turned = matches!(exif["orientation"].as_str(), Some("5" | "6" | "7" | "8"));
                Some(if turned { (height, width) } else { (width, height) })
            });
            // As 0:01:05.123
            let duration = asset["duration"].as_str().and_then(|text| {
                let mut seconds = 0.;
                for part in text.split(':') {
                    seconds = seconds * 60. + part.parse::<f64>().ok()?;
                }
                (seconds > 0.).then(|| seconds.round().max(1.) as u32)
            });
            let date = asset["localDateTime"]
                .as_str()
                .or(asset["fileCreatedAt"].as_str())
                .and_then(iso_seconds)
                .unwrap_or_default();
            photos.push(Photo {
                id: id.to_string(),
                name: file_name(asset["originalFileName"].as_str().unwrap_or_default(), id),
                source: id.to_string(),
                date,
                video: asset["type"].as_str() == Some("VIDEO"),
                live: false,
                size,
                duration,
                location: location(&exif["latitude"], &exif["longitude"]),
                favorite: asset["isFavorite"].as_bool(),
                modified: asset["updatedAt"].as_str().and_then(iso_seconds).unwrap_or(date),
                ..Photo::default()
            });
        }
        match assets["nextPage"].as_str().and_then(|next| next.parse().ok()) {
            Some(next) if next > page => page = next,
            _ => break,
        }
    }
    Ok(photos)
}

/// The text inside the first `local` element of `xml`, whatever its prefix
fn element<'a>(xml: &'a str, local: &str) -> Option<&'a str> {
    let mut rest = xml;
    while let Some(at) = rest.find(local) {
        let before = rest[..at].chars().next_back();
        let after = rest[at + local.len()..].chars().next();
        if matches!(before, Some(':' | '<')) && matches!(after, Some('>' | ' ')) {
            let open = &rest[..at];
            // Not a closing tag
            if !open.ends_with("</") && !open.rsplit('<').next().is_some_and(|tag| tag.starts_with('/')) {
                let start = at + rest[at..].find('>')? + 1;
                if rest[..start].ends_with("/>") {
                    return None;
                }
                let end = start + rest[start..].find("</")?;
                return Some(&rest[start..end]);
            }
        }
        rest = &rest[at + local.len()..];
    }
    None
}

/// The values in `local`, which Nextcloud sends as JSON or as XML inside
fn nested(xml: &str, local: &str, names: &[&str]) -> serde_json::Value {
    let Some(start) = xml.find(local) else {
        return serde_json::Value::Null;
    };
    let rest = &xml[start + local.len()..];
    let inside = &rest[..rest.find(local).unwrap_or(rest.len())];
    let inside = inside.strip_prefix('>').unwrap_or(inside);
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(&unescape(inside.split("</").next().unwrap_or_default())) {
        return json;
    }
    let mut map = serde_json::Map::new();
    for name in names {
        if let Some(number) = element(inside, name).and_then(|text| text.trim().parse::<f64>().ok()) {
            map.insert(name.to_string(), number.into());
        }
    }
    serde_json::Value::Object(map)
}

fn unescape(text: &str) -> String {
    crate::comic::unescape(text)
}

async fn list_nextcloud(account: &Account) -> Result<Vec<Photo>, String> {
    let user = glib::Uri::escape_string(&account.user, None, false);
    let body = format!(
        r#"<?xml version="1.0"?>
<d:searchrequest xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns" xmlns:nc="http://nextcloud.org/ns">
 <d:basicsearch>
  <d:select><d:prop>
   <oc:fileid/><d:getcontenttype/><d:getlastmodified/>
   <nc:metadata-photos-size/><nc:metadata-photos-original_date_time/><nc:metadata-photos-gps/>
  </d:prop></d:select>
  <d:from><d:scope><d:href>/files/{user}</d:href><d:depth>infinity</d:depth></d:scope></d:from>
  <d:where><d:or>
   <d:like><d:prop><d:getcontenttype/></d:prop><d:literal>image/%</d:literal></d:like>
   <d:like><d:prop><d:getcontenttype/></d:prop><d:literal>video/%</d:literal></d:like>
  </d:or></d:where>
  <d:orderby/>
 </d:basicsearch>
</d:searchrequest>"#
    );
    let answer = request(
        account,
        "SEARCH",
        &format!("{}/remote.php/dav/", account.url),
        Some(("text/xml", body.as_bytes())),
    )
    .await?;
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    let text = answer.text();
    // Something else than a list, which would empty the library
    if !text.contains("multistatus") {
        return Err("Unexpected answer".into());
    }
    let mut photos = Vec::new();
    for response in text.split("response>").skip(1) {
        let Some(href) = element(response, "href").map(unescape) else {
            continue;
        };
        let Some(id) = element(response, "fileid") else {
            continue;
        };
        let kind = element(response, "getcontenttype").unwrap_or_default();
        let video = kind.starts_with("video/");
        if !video && !kind.starts_with("image/") {
            continue;
        }
        let name = glib::Uri::unescape_string(href.rsplit('/').next().unwrap_or_default(), None::<&str>)
            .map_or_else(String::new, |name| name.to_string());
        let modified = element(response, "getlastmodified")
            .and_then(|date| chrono::DateTime::parse_from_rfc2822(date).ok())
            .map_or(0, |date| date.timestamp());
        let taken = element(response, "metadata-photos-original_date_time")
            .and_then(|date| date.trim().parse::<i64>().ok())
            .unwrap_or(modified);
        let size = nested(response, "metadata-photos-size", &["width", "height"]);
        let gps = nested(response, "metadata-photos-gps", &["latitude", "longitude"]);
        photos.push(Photo {
            id: id.trim().to_string(),
            name: file_name(&name, id.trim()),
            source: href,
            date: local_seconds(taken),
            video,
            live: false,
            size: dimensions(&size["width"], &size["height"]),
            duration: None,
            location: location(&gps["latitude"], &gps["longitude"]),
            modified,
            ..Photo::default()
        });
    }
    Ok(photos)
}

async fn list_photoprism(account: &Account) -> Result<Vec<Photo>, String> {
    // Counts files, of which a photo has several: a page of merged photos
    // is shorter than asked for, and one may go on in the next
    const PAGE: usize = 1000;
    let mut found: Vec<serde_json::Value> = Vec::new();
    let mut offset = 0;
    loop {
        let answer = request(
            account,
            "GET",
            &format!("{}/api/v1/photos?count={PAGE}&offset={offset}&merged=true&order=newest", account.url),
            None,
        )
        .await?;
        if answer.status >= 300 {
            return Err(failed(&answer));
        }
        let serde_json::Value::Array(list) = answer.json()? else {
            return Err("Unexpected answer".into());
        };
        if list.is_empty() {
            break;
        }
        for mut photo in list {
            match found.last_mut() {
                Some(last) if photo["UID"].is_string() && last["UID"] == photo["UID"] => {
                    if let (Some(files), Some(more)) = (last["Files"].as_array_mut(), photo["Files"].as_array_mut()) {
                        files.append(more);
                    }
                }
                _ => found.push(photo),
            }
        }
        offset += PAGE;
    }
    let mut photos = Vec::new();
    for photo in &found {
        let kind = photo["Type"].as_str().unwrap_or_default();
        if kind == "document" {
            continue;
        }
        let Some(id) = photo["UID"].as_str() else {
            continue;
        };
        let files = photo["Files"].as_array().cloned().unwrap_or_default();
        let primary = files
            .iter()
            .find(|file| file["Primary"].as_bool() == Some(true))
            .or(files.first());
        let Some(primary) = primary else {
            continue;
        };
        let primary_name = primary["Name"].as_str().unwrap_or_default();
        // The original, of which the primary JPEG was made: a video,
        // a RAW or a GIF
        let original = files
            .iter()
            .find(|file| {
                file["Name"]
                    .as_str()
                    .is_some_and(|name| [".jpg", ".png"].iter().any(|x| format!("{name}{x}") == primary_name))
            })
            .unwrap_or(primary);
        let video = kind == "video";
        let (Some(original_hash), Some(preview_hash)) = (original["Hash"].as_str(), primary["Hash"].as_str())
        else {
            continue;
        };
        let date = photo["TakenAtLocal"].as_str().and_then(iso_seconds).unwrap_or_default();
        photos.push(Photo {
            id: id.to_string(),
            // Uploads are renamed, and keep their first name beside
            name: file_name(
                original["OriginalName"]
                    .as_str()
                    .filter(|name| !name.is_empty())
                    .or(original["Name"].as_str())
                    .unwrap_or_default(),
                id,
            ),
            source: format!("{original_hash}:{preview_hash}"),
            date,
            video,
            live: false,
            size: dimensions(&photo["Width"], &photo["Height"]),
            duration: video
                .then(|| photo["Duration"].as_u64())
                .flatten()
                .map(|nanos| (nanos / 1_000_000_000).max(1) as u32),
            location: location(&photo["Lat"], &photo["Lng"]),
            modified: photo["UpdatedAt"].as_str().and_then(iso_seconds).unwrap_or(date),
            ..Photo::default()
        });
    }
    Ok(photos)
}

// Index

fn index_path(account: &Account) -> PathBuf {
    account.dir().join("index.tsv")
}

fn index_line(photo: &Photo) -> String {
    let (width, height) = photo.size.unwrap_or((0, 0));
    let (lat, lon) = photo.location.map_or((String::new(), String::new()), |(lat, lon)| {
        (lat.to_string(), lon.to_string())
    });
    format!(
        "{}\t{}\t{}\t{}\t{}\t{width}\t{height}\t{}\t{lat}\t{lon}\t{}\n",
        photo.id,
        photo.name,
        photo.source,
        photo.date,
        if photo.video { 1 } else if photo.live { 2 } else { 0 },
        photo.duration.unwrap_or(0),
        photo.modified
    )
}

/// The library's items of every account, from their indexes; blocks
pub fn items() -> Vec<Item> {
    let mut items = Vec::new();
    for account in accounts() {
        let Ok(file) = std::fs::File::open(index_path(&account)) else {
            continue;
        };
        let dir = account.dir();
        for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
            let parts: Vec<&str> = line.split('\t').collect();
            let [id, name, _source, date, video, width, height, duration, lat, lon, modified] = parts[..] else {
                continue;
            };
            let size = width.parse().ok().zip(height.parse().ok()).filter(|(width, _)| *width > 0);
            items.push(Item {
                path: dir.join(id).join(name),
                date: date.parse().unwrap_or_default(),
                video: video == "1",
                location: lat.parse().ok().zip(lon.parse().ok()),
                modified: modified.parse().unwrap_or_default(),
                size,
                duration: duration.parse().ok().filter(|seconds| *seconds > 0),
                live: video == "2",
            });
        }
    }
    items
}

/// The account and source of a cloud photo's `path`
fn find(path: &Path) -> Option<(Account, String)> {
    let relative = path.strip_prefix(root()).ok()?;
    let mut parts = relative.iter().map(|part| part.to_string_lossy().into_owned());
    let (account_id, id) = (parts.next()?, parts.next()?);
    let account = accounts().into_iter().find(|account| account.id == account_id)?;
    let known = SOURCES.with_borrow(|sources| sources.contains_key(&account.id));
    if !known {
        let text = std::fs::read_to_string(index_path(&account)).unwrap_or_default();
        let map = text
            .lines()
            .filter_map(|line| {
                let mut parts = line.split('\t');
                let id = parts.next()?.to_string();
                let _name = parts.next();
                Some((id, parts.next()?.to_string()))
            })
            .collect();
        SOURCES.with_borrow_mut(|sources| sources.insert(account.id.clone(), map));
    }
    let source = SOURCES.with_borrow(|sources| sources.get(&account.id)?.get(&id).cloned())?;
    Some((account, source))
}

fn origin(url: &str) -> String {
    glib::Uri::parse(url, glib::UriFlags::NONE).map_or_else(
        |_| url.to_string(),
        |uri| {
            let port = if uri.port() > 0 { format!(":{}", uri.port()) } else { String::new() };
            let host = uri.host().unwrap_or_default();
            // An IPv6 address goes in brackets
            let host = if host.contains(':') { format!("[{host}]") } else { host.to_string() };
            format!("{}://{host}{port}", uri.scheme())
        },
    )
}

async fn original_url(account: &Account, id: &str, source: &str) -> Result<String, String> {
    let url = &account.url;
    Ok(match account.service {
        Service::Ente if url == ENTE_API => format!("https://files.ente.com/?fileID={id}"),
        Service::Ente => format!("{url}/files/download/{id}?token={}", ente_token(account).await?),
        Service::Dropbox => dropbox_content("download", &serde_json::json!({ "path": source })),
        Service::Immich => format!("{url}/api/assets/{source}/original"),
        Service::Nextcloud | Service::WebDav => format!("{}{source}", origin(url)),
        Service::Jellyfin => format!("{url}/Items/{id}/Download"),
        Service::Komga => format!("{url}/api/v1/books/{source}/file"),
        Service::Kavita => format!("{url}/api/Download/chapter?chapterId={id}"),
        // Signed, so made where it is asked for
        Service::S3 => return Err("Signed requests only".into()),
        Service::PhotoPrism => {
            let token = login(account).await?.download;
            let hash = source.split(':').next().unwrap_or_default();
            format!("{url}/api/v1/dl/{hash}?t={token}")
        }
    })
}

/// The server's preview of the cloud photo at `path`, about 1000 pixels
/// across or more. A server that takes long is not waited for, as the other
/// thumbnails wait their turn meanwhile.
pub async fn preview(path: &Path) -> Option<glib::Bytes> {
    glib::future_with_timeout(std::time::Duration::from_secs(30), load_preview(path)).await.ok()?
}

async fn load_preview(path: &Path) -> Option<glib::Bytes> {
    let (account, source) = find(path)?;
    // Plain storage has no previews: the photo itself, but no long video
    if matches!(account.service, Service::WebDav | Service::S3) {
        if crate::library::is_video_name(path) {
            return None;
        }
        fetch(path).await.ok()?;
        let path = path.to_path_buf();
        return gio::spawn_blocking(move || match crate::library::shelf(&path) {
            Some(_) => crate::book::cover(&path),
            None => crate::raw::is_raw(&path).then(|| crate::raw::picture(&path)).flatten().or_else(|| std::fs::read(&path).ok()),
        })
        .await
        .ok()
        .flatten()
        .map(glib::Bytes::from_owned);
    }
    let url = &account.url;
    let id = path.parent()?.file_name()?.to_string_lossy().into_owned();
    let address = match account.service {
        Service::Immich => format!("{url}/api/assets/{source}/thumbnail?size=preview"),
        Service::Jellyfin => format!("{url}/Items/{id}/Images/Primary?maxHeight=900"),
        Service::Komga => format!("{url}/api/v1/books/{id}/thumbnail"),
        Service::Kavita => {
            let key = login(&account).await.ok()?.preview;
            format!("{url}/api/Image/chapter-cover?chapterId={id}&apiKey={key}")
        }
        Service::WebDav | Service::S3 => return None,
        Service::Nextcloud => format!("{url}/index.php/core/preview?fileId={id}&x=1024&y=1024&a=1"),
        Service::PhotoPrism => {
            let token = login(&account).await.ok()?.preview;
            let hash = source.split(':').nth(1)?;
            format!("{url}/api/v1/t/{hash}/{token}/fit_1280")
        }
        Service::Ente if url == ENTE_API => format!("https://thumbnails.ente.com/?fileID={id}"),
        Service::Ente => format!("{url}/files/preview/{id}?token={}", ente_token(&account).await.ok()?),
        Service::Dropbox => dropbox_content(
            "get_thumbnail_v2",
            &serde_json::json!({
                "resource": { ".tag": "path", "path": source },
                "format": "jpeg",
                "size": "w1024h768",
                "mode": "bestfit",
            }),
        ),
    };
    let answer = request(&account, "GET", &address, None).await.ok()?;
    if answer.status != 200 {
        return None;
    }
    // Ente's are encrypted with the photo's key
    if account.service == Service::Ente {
        let source = EnteSource::parse(&source)?;
        let data = gio::spawn_blocking(move || open_stream(&answer.body, &source.thumbnail, &source.key))
            .await
            .ok()
            .flatten()?;
        return Some(glib::Bytes::from_owned(data));
    }
    Some(answer.body)
}

/// Downloads the cloud photo at `path`, once even when asked for twice
pub async fn fetch(path: &Path) -> Result<(), String> {
    if path.exists() {
        return Ok(());
    }
    let (sender, receiver) = async_channel::bounded(1);
    let first = FETCHING.with_borrow_mut(|fetching| {
        let waiting = fetching.entry(path.to_path_buf()).or_default();
        waiting.push(sender);
        waiting.len() == 1
    });
    if first {
        let path = path.to_path_buf();
        // On its own, so it ends also when who asked first no longer waits
        glib::spawn_future_local(async move {
            let result = download(&path).await;
            for sender in FETCHING.with_borrow_mut(|fetching| fetching.remove(&path)).unwrap_or_default() {
                let _ = sender.try_send(result.clone());
            }
        });
    }
    receiver.recv().await.unwrap_or_else(|_| Err("Download stopped".into()))
}

async fn download(path: &Path) -> Result<(), String> {
    let (account, source) = find(path).ok_or_else(|| "This photo is no longer in the cloud".to_string())?;
    let id = path
        .parent()
        .and_then(|dir| dir.file_name())
        .map(|id| id.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut attempt = 0;
    let input = loop {
        let login = login(&account).await?;
        // Again for each sign-in, as its token may be in the address
        let (url, headers) = if account.service == Service::S3 {
            files::s3_request(&account, "GET", &source, &[], "UNSIGNED-PAYLOAD").await?
        } else {
            (original_url(&account, &id, &source).await?, login.headers.clone())
        };
        let message = trust::message("GET", &url)?;
        if let Some(request) = message.request_headers() {
            for (name, value) in &headers {
                request.replace(name, value);
            }
        }
        let input = session()
            .send_future(&message, glib::Priority::DEFAULT)
            .await
            .map_err(|err| err.to_string())?;
        let status = message.status().into_glib() as u32;
        if attempt == 0 && signed_out(&account, status) {
            attempt += 1;
            forget_login(&account, &login);
            continue;
        }
        if status >= 300 {
            return Err(failed(&Answer { status, body: glib::Bytes::from_static(b"") }));
        }
        break input;
    };
    let dir = path.parent().ok_or("No folder")?;
    std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    let part = dir.join(".download");
    let output = gio::File::for_path(&part)
        .replace_future(None, false, gio::FileCreateFlags::REPLACE_DESTINATION, glib::Priority::DEFAULT)
        .await
        .map_err(|err| err.to_string())?;
    if account.service == Service::Ente {
        let Some(source) = EnteSource::parse(&source) else {
            let _ = std::fs::remove_file(&part);
            return Err("This photo's key is missing".into());
        };
        if let Err(err) = decrypt_stream(&input, output.upcast_ref(), &source.key, &source.file).await {
            let _ = std::fs::remove_file(&part);
            return Err(err);
        }
        // A Live Photo comes as a ZIP of the photo and its video
        if source.live {
            let target = path.to_path_buf();
            return gio::spawn_blocking(move || unpack_live(&part, &target))
                .await
                .unwrap_or_else(|_| Err("Could not unpack the Live Photo".into()));
        }
        return std::fs::rename(&part, path).map_err(|err| err.to_string());
    }
    output
        .splice_future(
            &input,
            gio::OutputStreamSpliceFlags::CLOSE_SOURCE | gio::OutputStreamSpliceFlags::CLOSE_TARGET,
            glib::Priority::DEFAULT,
        )
        .await
        .map_err(|err| {
            let _ = std::fs::remove_file(&part);
            err.to_string()
        })?;
    std::fs::rename(&part, path).map_err(|err| err.to_string())
}

// Accounts

/// Calls `callback` when an account is added or removed, or the setting to
/// keep copies changes, until it returns `Break`
pub fn connect_changed(callback: impl Fn() -> glib::ControlFlow + 'static) {
    LISTENERS.with_borrow_mut(|listeners| listeners.push(Rc::new(callback)));
}

/// Lists the photos again soon, and tells the library
pub fn refresh() {
    LAST_SYNC.set(None);
    tell(&LISTENERS);
}

/// Signs in to a new account and keeps it, with its password in the keyring
pub async fn add(service: Service, url: &str, user: &str, secret: &str) -> Result<Account, String> {
    add_account(Account::new(service, url, user), secret).await
}

/// [`add`] for an `account` made already
async fn add_account(account: Account, secret: &str) -> Result<Account, String> {
    let service = account.service;
    check_new(&account)?;
    // Checks the sign-in, and that the server lists photos
    let login = sign_in(&account, secret).await?;
    LOGINS.with_borrow_mut(|logins| logins.insert(account.id.clone(), login));
    if let Err(err) = list_first(&account).await {
        LOGINS.with_borrow_mut(|logins| logins.remove(&account.id));
        return Err(err);
    }
    if !(service == Service::PhotoPrism && account.user.is_empty()) {
        store_secret(&account, secret).await?;
    }
    keep_account(&account)?;
    Ok(account)
}

/// Whether `account` is not signed in to yet, as twice would show each of
/// its photos twice
fn check_new(account: &Account) -> Result<(), String> {
    let known = accounts().iter().any(|other| {
        other.service == account.service && other.url == account.url && other.user.eq_ignore_ascii_case(&account.user)
    });
    // Two API keys of one server may be two people's
    let key = matches!(account.service, Service::Immich | Service::Komga | Service::Kavita) && account.user.is_empty();
    if known && !key { Err("This account is added already".into()) } else { Ok(()) }
}

/// Adds `account` to the ones signed in to
fn keep_account(account: &Account) -> Result<(), String> {
    let mut all = accounts();
    all.push(account.clone());
    save_accounts(&all);
    if !accounts().contains(account) {
        return Err("Could not save the account".into());
    }
    refresh();
    Ok(())
}

/// A quick check that signing in worked
async fn list_first(account: &Account) -> Result<(), String> {
    let (method, url, body) = match account.service {
        Service::Immich => (
            "POST",
            format!("{}/api/search/metadata", account.url),
            Some(r#"{"page":1,"size":1}"#.to_string()),
        ),
        Service::Nextcloud => (
            "PROPFIND",
            format!(
                "{}/remote.php/dav/files/{}/",
                account.url,
                glib::Uri::escape_string(&account.user, None, false)
            ),
            None,
        ),
        Service::PhotoPrism => ("GET", format!("{}/api/v1/photos?count=1", account.url), None),
        Service::WebDav => ("PROPFIND", format!("{}/", account.url), None),
        Service::Jellyfin => ("GET", format!("{}/Users/Me", account.url), None),
        Service::Komga => ("GET", format!("{}/api/v1/books?size=1", account.url), None),
        Service::Kavita => ("GET", format!("{}/api/Library/libraries", account.url), None),
        Service::S3 => return files::s3_objects(account, "", true).await.map(|_| ()),
        Service::Ente | Service::Dropbox => return Ok(()),
    };
    let headers = LOGINS.with_borrow(|logins| logins.get(&account.id).cloned()).unwrap_or_default().headers;
    let mut headers = headers;
    if matches!(account.service, Service::Nextcloud | Service::WebDav) {
        headers.push(("Depth".into(), "0".into()));
    }
    let answer = send(method, &url, &headers, body.as_deref().map(|body| ("application/json", body.as_bytes()))).await?;
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    Ok(())
}

/// Signs out of `account`, and removes its photos from this computer
pub async fn remove(account: &Account) {
    forget_secret(account).await;
    LOGINS.with_borrow_mut(|logins| logins.remove(&account.id));
    SOURCES.with_borrow_mut(|sources| sources.remove(&account.id));
    ENTE_KEYS.with_borrow_mut(|keys| keys.remove(&account.id));
    ENTE_ALBUMS.with_borrow_mut(|albums| albums.remove(&account.id));
    let all: Vec<Account> = accounts().into_iter().filter(|other| other.id != account.id).collect();
    save_accounts(&all);
    // Backups to it end, and what was sent to it is forgotten
    let settings = gio::Settings::new(config::APP_ID);
    if settings.string("backup-account") == account.id {
        let _ = settings.set_string("backup-account", "");
    }
    let _ = std::fs::remove_file(backed_up_path(account));
    let dir = account.dir();
    let _ = gio::spawn_blocking(move || std::fs::remove_dir_all(dir)).await;
    refresh();
}

// Syncing

/// Lists every account's photos again, at most every few minutes unless
/// `now`; true when any changed
pub async fn sync(now: bool) -> bool {
    let accounts = accounts();
    if accounts.is_empty() {
        return false;
    }
    if !now && LAST_SYNC.get().is_some_and(|last| last.elapsed().as_secs() < 300) {
        return false;
    }
    LAST_SYNC.set(Some(std::time::Instant::now()));
    let mut changed = false;
    for account in &accounts {
        let photos = match list(account).await {
            Ok(photos) => photos,
            Err(err) => {
                tracing::warn!("Could not list {}: {err}", account.title());
                continue;
            }
        };
        // Removed while it was listed
        if !self::accounts().contains(account) {
            continue;
        }
        let _ = std::fs::create_dir_all(account.dir());
        keep_server_favorites(account, &photos);
        merge_progress(account, &photos).await;
        keep_series(account, &photos);
        match list_albums(account).await {
            Ok(albums) => changed |= albums,
            Err(err) => tracing::warn!("Could not list the albums of {}: {err}", account.title()),
        }
        let text: String = photos.iter().map(index_line).collect();
        let path = index_path(account);
        if std::fs::read_to_string(&path).ok().as_deref() == Some(text.as_str()) {
            continue;
        }
        let _ = std::fs::create_dir_all(account.dir());
        let temp = path.with_extension("tsv.new");
        if std::fs::write(&temp, text).is_ok() && std::fs::rename(&temp, &path).is_ok() {
            changed = true;
            SOURCES.with_borrow_mut(|sources| sources.remove(&account.id));
            tracing::debug!("{} photos in {}", photos.len(), account.title());
        }
    }
    if keep_copies() {
        glib::spawn_future_local(copy_all());
    } else {
        let _ = gio::spawn_blocking(trim_cache).await;
    }
    changed
}

/// Keeps which series each of the account's books is in
fn keep_series(account: &Account, photos: &[Photo]) {
    let text: String = photos
        .iter()
        .filter_map(|photo| {
            let (name, number) = photo.series.as_ref()?;
            Some(format!("{}\t{}\t{number}\n", photo.id, name.replace(['\t', '\n', '\r'], " ")))
        })
        .collect();
    if !text.is_empty() {
        let _ = std::fs::create_dir_all(account.dir());
        let _ = std::fs::write(account.dir().join("series.tsv"), text);
    }
}

/// The books of `paths` on servers that know their series, in order; the
/// others are given back
pub fn series(paths: Vec<PathBuf>) -> (Vec<crate::comic::Series>, Vec<PathBuf>) {
    let mut known: HashMap<PathBuf, (PathBuf, String, f64)> = HashMap::new();
    for account in accounts() {
        let dir = account.dir();
        for line in std::fs::read_to_string(dir.join("series.tsv")).unwrap_or_default().lines() {
            if let [id, name, number] = line.split('\t').collect::<Vec<_>>()[..] {
                let series = dir.join(format!("series:{}", name.replace('/', "-")));
                known.insert(dir.join(id), (series, name.to_string(), number.parse().unwrap_or(0.)));
            }
        }
    }
    let mut all: HashMap<PathBuf, (String, Vec<(f64, PathBuf)>)> = HashMap::new();
    let mut others = Vec::new();
    for path in paths {
        match path.parent().and_then(|dir| known.get(dir)) {
            Some((id, name, number)) => {
                all.entry(id.clone()).or_insert_with(|| (name.clone(), Vec::new())).1.push((*number, path));
            }
            None => others.push(path),
        }
    }
    let series = all
        .into_iter()
        .map(|(id, (name, mut books))| {
            books.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.file_name().cmp(&b.1.file_name())));
            crate::comic::Series { id, name, books: books.into_iter().map(|(_, path)| path).collect() }
        })
        .collect();
    (series, others)
}

/// Downloads every cloud photo not on this computer yet, one at a time
async fn copy_all() {
    if COPYING.replace(true) {
        return;
    }
    let missing = gio::spawn_blocking(|| {
        items().into_iter().map(|item| item.path).filter(|path| !path.exists() && !is_streamed(path)).collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    for path in missing {
        // Goes on at a later sync when the network costs money now
        if !keep_copies() || gio::NetworkMonitor::default().is_network_metered() {
            break;
        }
        if let Err(err) = fetch(&path).await {
            tracing::debug!("Could not copy {}: {err}", path.display());
        }
    }
    COPYING.set(false);
}

/// Without kept copies, removes the photos downloaded longest ago once
/// they take more than `CACHE_LIMIT`
fn trim_cache() {
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = Vec::new();
    let Ok(accounts) = std::fs::read_dir(root()) else {
        return;
    };
    for account in accounts.flatten() {
        for photo in std::fs::read_dir(account.path()).into_iter().flatten().flatten() {
            for file in std::fs::read_dir(photo.path()).into_iter().flatten().flatten() {
                if let Ok(metadata) = file.metadata() {
                    let used = metadata.accessed().or_else(|_| metadata.modified()).unwrap_or(std::time::UNIX_EPOCH);
                    files.push((used, metadata.len(), file.path()));
                }
            }
        }
    }
    let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
    files.sort();
    for (_, size, path) in files {
        if total <= CACHE_LIMIT {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= size;
        }
    }
}

// Ente
//
// Everything on Ente's servers is encrypted with keys only its users have:
// the password unlocks the master key, which unlocks the albums' keys, which
// unlock each photo's key. See Ente's own command-line tool, which this
// follows.

const ENTE_API: &str = "https://api.ente.com";
/// Ente encrypts files in pieces of 4 MB, each 17 bytes longer once encrypted
const ENTE_CHUNK: usize = 4 * 1024 * 1024 + 17;

/// An Ente account's keys and token, kept in the keyring
#[derive(Clone)]
struct EnteKeys {
    token: String,
    master: Vec<u8>,
    secret: Vec<u8>,
    public: Vec<u8>,
    user: i64,
}

impl EnteKeys {
    fn to_json(&self) -> String {
        serde_json::json!({
            "token": self.token,
            "master": glib::base64_encode(&self.master).as_str(),
            "secret": glib::base64_encode(&self.secret).as_str(),
            "public": glib::base64_encode(&self.public).as_str(),
            "user": self.user,
        })
        .to_string()
    }

    fn from_json(text: &str) -> Option<Self> {
        let json: serde_json::Value = serde_json::from_str(text).ok()?;
        Some(Self {
            token: json["token"].as_str()?.to_string(),
            master: unbase64(json["master"].as_str()?),
            secret: unbase64(json["secret"].as_str()?),
            public: unbase64(json["public"].as_str()?),
            user: json["user"].as_i64()?,
        })
    }
}

/// What the index keeps of an Ente photo to download it: its key, and the
/// headers of the photo and its thumbnail
struct EnteSource {
    key: Vec<u8>,
    file: Vec<u8>,
    thumbnail: Vec<u8>,
    live: bool,
}

impl EnteSource {
    fn parse(source: &str) -> Option<Self> {
        let mut parts = source.split(':');
        Some(Self {
            key: unbase64(parts.next()?),
            file: unbase64(parts.next()?),
            thumbnail: unbase64(parts.next()?),
            live: parts.next() == Some("2"),
        })
    }
}

fn unbase64(text: &str) -> Vec<u8> {
    glib::base64_decode(text)
}

fn ente_headers(token: &str) -> Vec<(String, String)> {
    vec![
        ("X-Auth-Token".into(), token.to_string()),
        ("X-Client-Package".into(), "io.ente.photos".into()),
    ]
}

async fn ente_token(account: &Account) -> Result<String, String> {
    login(account).await?;
    ENTE_KEYS
        .with_borrow(|all| all.get(&account.id).map(|keys| keys.token.clone()))
        .ok_or_else(|| "Sign in to Ente again".to_string())
}

/// Opens a secret box: XSalsa20 and Poly1305
fn open_box(cipher: &[u8], nonce: &[u8], key: &[u8]) -> Option<Vec<u8>> {
    use dryoc::classic::crypto_secretbox::crypto_secretbox_open_easy;
    let nonce: &[u8; 24] = nonce.try_into().ok()?;
    let key: &[u8; 32] = key.try_into().ok()?;
    let mut message = vec![0; cipher.len().checked_sub(16)?];
    crypto_secretbox_open_easy(&mut message, cipher, nonce, key).ok()?;
    Some(message)
}

/// Opens a box sealed to the account's key pair
fn open_sealed(cipher: &[u8], public: &[u8], secret: &[u8]) -> Option<Vec<u8>> {
    use dryoc::classic::crypto_box::crypto_box_seal_open;
    let public: &[u8; 32] = public.try_into().ok()?;
    let secret: &[u8; 32] = secret.try_into().ok()?;
    let mut message = vec![0; cipher.len().checked_sub(48)?];
    crypto_box_seal_open(&mut message, cipher, public, secret).ok()?;
    Some(message)
}

/// Decrypts XChaCha20-Poly1305 secret stream `data` held in memory
fn open_stream(data: &[u8], header: &[u8], key: &[u8]) -> Option<Vec<u8>> {
    use dryoc::classic::crypto_secretstream_xchacha20poly1305::*;
    let mut state = State::new();
    crypto_secretstream_xchacha20poly1305_init_pull(&mut state, header.try_into().ok()?, key.try_into().ok()?);
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks(ENTE_CHUNK) {
        let mut message = vec![0; chunk.len().checked_sub(17)?];
        let mut tag = 0;
        crypto_secretstream_xchacha20poly1305_pull(&mut state, &mut message, &mut tag, chunk, None).ok()?;
        out.extend_from_slice(&message);
    }
    Some(out)
}

/// Decrypts a downloading file piece by piece into `output`
async fn decrypt_stream(
    input: &gio::InputStream,
    output: &gio::OutputStream,
    key: &[u8],
    header: &[u8],
) -> Result<(), String> {
    use dryoc::classic::crypto_secretstream_xchacha20poly1305::*;
    let broken = || "Could not decrypt the photo".to_string();
    let mut state = State::new();
    crypto_secretstream_xchacha20poly1305_init_pull(
        &mut state,
        header.try_into().map_err(|_| broken())?,
        key.try_into().map_err(|_| broken())?,
    );
    loop {
        let (buffer, read, _) = input
            .read_all_future(vec![0u8; ENTE_CHUNK], glib::Priority::DEFAULT)
            .await
            .map_err(|(_, err)| err.to_string())?;
        if read == 0 {
            break;
        }
        let mut message = vec![0; read.checked_sub(17).ok_or_else(broken)?];
        let mut tag = 0;
        crypto_secretstream_xchacha20poly1305_pull(&mut state, &mut message, &mut tag, &buffer[..read], None)
            .map_err(|_| broken())?;
        output
            .write_all_future(message, glib::Priority::DEFAULT)
            .await
            .map_err(|(_, err)| err.to_string())?;
        if tag == dryoc::constants::CRYPTO_SECRETSTREAM_XCHACHA20POLY1305_TAG_FINAL || read < ENTE_CHUNK {
            break;
        }
    }
    output.close_future(glib::Priority::DEFAULT).await.map_err(|err| err.to_string())
}

/// Saves the photo of the Live Photo ZIP at `zip` as `path`, and its video
/// beside it as a .MOV, as iPhones keep them
fn unpack_live(zip: &Path, path: &Path) -> Result<(), String> {
    let data = std::fs::read(zip).map_err(|err| err.to_string())?;
    let _ = std::fs::remove_file(zip);
    let entries = unzip(&data).ok_or("Could not unpack the Live Photo")?;
    let is_video = |name: &str| {
        let lower = name.to_lowercase();
        [".mov", ".mp4"].iter().any(|x| lower.ends_with(x))
    };
    for (name, bytes) in &entries {
        if is_video(name) {
            let _ = std::fs::write(path.with_extension("MOV"), bytes);
        }
    }
    let (_, photo) = entries.iter().find(|(name, _)| !is_video(name)).ok_or("No photo in the Live Photo")?;
    let temp = path.with_extension("part");
    std::fs::write(&temp, photo).map_err(|err| err.to_string())?;
    std::fs::rename(&temp, path).map_err(|err| err.to_string())
}

/// The files in ZIP `data`, read from its central directory
fn unzip(data: &[u8]) -> Option<Vec<(String, Vec<u8>)>> {
    use std::io::Read;
    let u16_at = |at: usize| Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?) as usize);
    let u32_at = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize);
    let end = (0..data.len().saturating_sub(21)).rev().find(|&at| u32_at(at) == Some(0x0605_4b50))?;
    let count = u16_at(end + 10)?;
    let mut at = u32_at(end + 16)?;
    let mut files = Vec::new();
    for _ in 0..count {
        if u32_at(at)? != 0x0201_4b50 {
            return None;
        }
        let method = u16_at(at + 10)?;
        let size = u32_at(at + 20)?;
        let (name_len, extra_len, comment_len) = (u16_at(at + 28)?, u16_at(at + 30)?, u16_at(at + 32)?);
        let local = u32_at(at + 42)?;
        let name = String::from_utf8_lossy(data.get(at + 46..at + 46 + name_len)?).into_owned();
        at += 46 + name_len + extra_len + comment_len;
        let start = local + 30 + u16_at(local + 26)? + u16_at(local + 28)?;
        let packed = data.get(start..start + size)?;
        let bytes = match method {
            0 => packed.to_vec(),
            8 => {
                let mut out = Vec::new();
                flate2::read::DeflateDecoder::new(packed).read_to_end(&mut out).ok()?;
                out
            }
            _ => continue,
        };
        if !name.ends_with('/') {
            files.push((name, bytes));
        }
    }
    Some(files)
}

/// The decrypted JSON in an Ente `{data, header}` or metadata object
fn ente_json(data: &serde_json::Value, header: &serde_json::Value, key: &[u8]) -> serde_json::Value {
    let (Some(data), Some(header)) = (data.as_str(), header.as_str()) else {
        return serde_json::Value::Null;
    };
    open_stream(&unbase64(data), &unbase64(header), key)
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

async fn list_ente(account: &Account) -> Result<Vec<Photo>, String> {
    login(account).await?;
    let keys = ENTE_KEYS
        .with_borrow(|all| all.get(&account.id).cloned())
        .ok_or("Sign in to Ente again")?;
    let answer = request(account, "GET", &format!("{}/collections/v2?sinceTime=0", account.url), None).await?;
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    let collections = answer.json()?["collections"].as_array().cloned().unwrap_or_default();
    let mut photos: HashMap<i64, Photo> = HashMap::new();
    for collection in collections {
        if collection["isDeleted"].as_bool() == Some(true) {
            continue;
        }
        let encrypted = unbase64(collection["encryptedKey"].as_str().unwrap_or_default());
        let key = if collection["owner"]["id"].as_i64() == Some(keys.user) {
            let nonce = unbase64(collection["keyDecryptionNonce"].as_str().unwrap_or_default());
            open_box(&encrypted, &nonce, &keys.master)
        } else {
            open_sealed(&encrypted, &keys.public, &keys.secret)
        };
        let Some(key) = key else {
            continue;
        };
        // Hidden in Ente, so not shown here either
        if ente_hidden(&collection["magicMetadata"], &key) {
            continue;
        }
        let id = collection["id"].as_i64().unwrap_or_default();
        photos.extend(ente_files(account, id, move |file| ente_photo(file, &key)).await?);
    }
    Ok(photos.into_values().collect())
}

/// What `read` makes of each file in the album `id`, read on a thread as
/// their details are decrypted
async fn ente_files<T: Send + 'static>(
    account: &Account,
    id: i64,
    read: impl Fn(&serde_json::Value) -> Option<T> + Send + Sync + 'static,
) -> Result<Vec<T>, String> {
    let read = std::sync::Arc::new(read);
    let mut all = Vec::new();
    let mut since = 0;
    loop {
        let answer = request(
            account,
            "GET",
            &format!("{}/collections/v2/diff?collectionID={id}&sinceTime={since}", account.url),
            None,
        )
        .await?;
        if answer.status >= 300 {
            return Err(failed(&answer));
        }
        let json = answer.json()?;
        let diff = json["diff"].as_array().cloned().ok_or("Unexpected answer")?;
        let last = since;
        since = diff.iter().filter_map(|file| file["updationTime"].as_i64()).fold(since, i64::max);
        let read = read.clone();
        let found = gio::spawn_blocking(move || diff.iter().filter_map(|file| read(file)).collect::<Vec<_>>());
        all.extend(found.await.map_err(|_| "Could not read the album")?);
        if json["hasMore"].as_bool() != Some(true) || since == last {
            return Ok(all);
        }
    }
}

/// Whether the album or photo with these private details is hidden
fn ente_hidden(details: &serde_json::Value, key: &[u8]) -> bool {
    const HIDDEN: i64 = 2;
    ente_json(&details["data"], &details["header"], key)["visibility"].as_i64() == Some(HIDDEN)
}

/// The key of a file from an album's list, or `None` when it was deleted
fn ente_file_key(file: &serde_json::Value, key: &[u8]) -> Option<Vec<u8>> {
    if file["isDeleted"].as_bool() == Some(true) || file["file"]["encryptedData"].as_str() == Some("-") {
        return None;
    }
    open_box(
        &unbase64(file["encryptedKey"].as_str()?),
        &unbase64(file["keyDecryptionNonce"].as_str()?),
        key,
    )
}

/// The hash of a file from an album's list, as its uploader worked it out
fn ente_hash(file: &serde_json::Value, key: &[u8]) -> Option<String> {
    let file_key = ente_file_key(file, key)?;
    let metadata = ente_json(&file["metadata"]["encryptedData"], &file["metadata"]["decryptionHeader"], &file_key);
    metadata["hash"].as_str().map(str::to_string)
}

/// A photo from an album's list, decrypted with the album's `key`
fn ente_photo(file: &serde_json::Value, key: &[u8]) -> Option<(i64, Photo)> {
    let id = file["id"].as_i64()?;
    let file_key = ente_file_key(file, key)?;
    let metadata = ente_json(&file["metadata"]["encryptedData"], &file["metadata"]["decryptionHeader"], &file_key);
    if ente_hidden(&file["magicMetadata"], &file_key) {
        return None;
    }
    let public = &file["pubMagicMetadata"];
    let public = ente_json(&public["data"], &public["header"], &file_key);
    let kind = metadata["fileType"].as_i64().unwrap_or(0);
    let name = public["editedName"].as_str().or(metadata["title"].as_str()).unwrap_or_default();
    let micros = public["editedTime"]
        .as_i64()
        .filter(|time| *time != 0)
        .or(metadata["creationTime"].as_i64())
        .unwrap_or_default();
    let location = location(&public["lat"], &public["long"])
        .or_else(|| location(&metadata["latitude"], &metadata["longitude"]));
    let source = format!(
        "{}:{}:{}:{kind}",
        glib::base64_encode(&file_key),
        file["file"]["decryptionHeader"].as_str().unwrap_or_default(),
        file["thumbnail"]["decryptionHeader"].as_str().unwrap_or_default(),
    );
    Some((id, Photo {
        id: id.to_string(),
        name: file_name(name, &id.to_string()),
        source,
        date: local_seconds(micros / 1_000_000),
        video: kind == 1,
        live: kind == 2,
        size: dimensions(&public["w"], &public["h"]),
        duration: metadata["duration"].as_u64().filter(|seconds| *seconds > 0).map(|seconds| seconds as u32),
        location,
        modified: file["updationTime"].as_i64().unwrap_or_default() / 1_000_000,
        ..Photo::default()
    }))
}

/// An Ente server's address, Ente's own when left empty
pub fn ente_url(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    if url.is_empty() {
        ENTE_API.to_string()
    } else if url.contains("://") {
        url.to_string()
    } else {
        format!("https://{url}")
    }
}

/// The error Ente answered, or its status
fn ente_failed(answer: &Answer) -> String {
    answer
        .json()
        .ok()
        .and_then(|json| json["message"].as_str().map(str::to_string))
        .filter(|message| !message.is_empty())
        .unwrap_or_else(|| failed(answer))
}

fn ente_account(url: &str, email: &str) -> Account {
    Account { id: String::new(), service: Service::Ente, url: ente_url(url), user: email.trim().to_string() }
}

/// Asks Ente to email a code to sign in with
pub async fn ente_send_code(url: &str, email: &str) -> Result<(), String> {
    check_new(&ente_account(url, email))?;
    let body = serde_json::json!({ "email": email.trim(), "purpose": "login" }).to_string();
    let answer = send(
        "POST",
        &format!("{}/users/ott", ente_url(url)),
        &ente_headers(""),
        Some(("application/json", body.as_bytes())),
    )
    .await?;
    if answer.status >= 300 {
        return Err(ente_failed(&answer));
    }
    Ok(())
}

/// What signing in to Ente still needs
pub enum EnteStep {
    Done,
    /// A code from an authenticator app, for this session
    TwoFactor(String),
}

/// Signs in with the code Ente emailed
pub async fn ente_verify(url: &str, email: &str, password: &str, code: &str) -> Result<EnteStep, String> {
    let body = serde_json::json!({ "email": email.trim(), "ott": code.trim() }).to_string();
    let answer = send(
        "POST",
        &format!("{}/users/verify-email", ente_url(url)),
        &ente_headers(""),
        Some(("application/json", body.as_bytes())),
    )
    .await?;
    if answer.status >= 300 {
        return Err(ente_failed(&answer));
    }
    let json = answer.json()?;
    if json["keyAttributes"].is_object() && json["encryptedToken"].is_string() {
        ente_finish(url, email, password, &json).await?;
        return Ok(EnteStep::Done);
    }
    if let Some(session) = json["twoFactorSessionID"].as_str().filter(|session| !session.is_empty()) {
        return Ok(EnteStep::TwoFactor(session.to_string()));
    }
    if json["passkeySessionID"].as_str().is_some_and(|session| !session.is_empty()) {
        return Err("Blick cannot sign in with a passkey yet".into());
    }
    Err("Ente did not answer as expected".into())
}

/// Signs in with the code of an authenticator app
pub async fn ente_two_factor(url: &str, email: &str, password: &str, session: &str, code: &str) -> Result<(), String> {
    let body = serde_json::json!({ "sessionID": session, "code": code.trim() }).to_string();
    let answer = send(
        "POST",
        &format!("{}/users/two-factor/verify", ente_url(url)),
        &ente_headers(""),
        Some(("application/json", body.as_bytes())),
    )
    .await?;
    if answer.status >= 300 {
        return Err(ente_failed(&answer));
    }
    ente_finish(url, email, password, &answer.json()?).await
}

/// Unlocks the account's keys with the password, and keeps the account
async fn ente_finish(url: &str, email: &str, password: &str, json: &serde_json::Value) -> Result<(), String> {
    let attributes = &json["keyAttributes"];
    let salt = unbase64(attributes["kekSalt"].as_str().unwrap_or_default());
    let ops = attributes["opsLimit"].as_u64().unwrap_or(4);
    let memory = attributes["memLimit"].as_u64().unwrap_or(1 << 28) as usize;
    let password = password.to_string();
    // Slow on purpose, so off the main thread
    let kek = gio::spawn_blocking(move || {
        use dryoc::classic::crypto_pwhash::{PasswordHashAlgorithm, crypto_pwhash};
        let mut key = vec![0u8; 32];
        crypto_pwhash(&mut key, password.as_bytes(), &salt, ops, memory, PasswordHashAlgorithm::Argon2id13)
            .ok()
            .map(|_| key)
    })
    .await
    .ok()
    .flatten()
    .ok_or("Could not derive the key")?;
    let text = |name: &str| unbase64(attributes[name].as_str().unwrap_or_default());
    let master = open_box(&text("encryptedKey"), &text("keyDecryptionNonce"), &kek).ok_or("Wrong password")?;
    let secret = open_box(&text("encryptedSecretKey"), &text("secretKeyDecryptionNonce"), &master)
        .ok_or("Could not unlock the account's keys")?;
    let public = text("publicKey");
    let token = open_sealed(&unbase64(json["encryptedToken"].as_str().unwrap_or_default()), &public, &secret)
        .ok_or("Could not unlock the sign-in")?;
    let token = glib::base64_encode(&token).replace('+', "-").replace('/', "_");
    let keys = EnteKeys { token, master, secret, public, user: json["id"].as_i64().unwrap_or_default() };
    let account = Account { id: glib::uuid_string_random().to_string(), ..ente_account(url, email) };
    store_secret(&account, &keys.to_json()).await?;
    keep_account(&account)
}

// Dropbox

/// Blick's app on Dropbox, made at https://www.dropbox.com/developers/apps
/// with the files.metadata.read, files.content.read, files.content.write and
/// account_info.read permissions. An app key is no secret: Blick signs in
/// with PKCE, without the app's secret. Another key can be given when
/// building.
const DROPBOX_KEY: &str = match option_env!("BLICK_DROPBOX_KEY") {
    Some(key) => key,
    None => "i4731r94t8ql7uw",
};
const DROPBOX_API: &str = "https://api.dropboxapi.com";

/// Whether this build can sign in to Dropbox
pub fn dropbox_ready() -> bool {
    !DROPBOX_KEY.is_empty()
}

/// An address on Dropbox's content server that downloads with a GET, the
/// request's details in the address
fn dropbox_content(endpoint: &str, arg: &serde_json::Value) -> String {
    format!(
        "https://content.dropboxapi.com/2/files/{endpoint}?arg={}",
        glib::Uri::escape_string(&arg.to_string(), None, false)
    )
}

/// A token from Dropbox, and the lasting one when it gives one
async fn dropbox_token(fields: &[(&str, &str)]) -> Result<(String, Option<String>), String> {
    let mut form: Vec<(&str, &str)> = vec![("client_id", DROPBOX_KEY)];
    form.extend_from_slice(fields);
    let body = form
        .iter()
        .map(|(name, value)| format!("{name}={}", glib::Uri::escape_string(value, None, false)))
        .collect::<Vec<_>>()
        .join("&");
    let answer = send(
        "POST",
        &format!("{DROPBOX_API}/oauth2/token"),
        &[],
        Some(("application/x-www-form-urlencoded", body.as_bytes())),
    )
    .await?;
    if answer.status == 400 {
        tracing::warn!("Dropbox refused the sign-in: {}", String::from_utf8_lossy(&answer.body));
        return Err("Dropbox did not accept the code. Try again".into());
    }
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    let json = answer.json()?;
    let token = json["access_token"].as_str().ok_or("Dropbox sent no sign-in")?.to_string();
    Ok((token, json["refresh_token"].as_str().map(str::to_string)))
}

/// The page where the user lets Blick see their Dropbox, and the secret
/// that goes with the code it shows
pub fn dropbox_start() -> (String, String) {
    let verifier: String = (0..2).map(|_| glib::uuid_string_random().replace('-', "")).collect();
    let digest = glib::Checksum::new(glib::ChecksumType::Sha256)
        .map(|mut checksum| {
            checksum.update(verifier.as_bytes());
            checksum.digest()
        })
        .unwrap_or_default();
    let challenge = glib::base64_encode(&digest).replace('+', "-").replace('/', "_").replace('=', "");
    let url = format!(
        "https://www.dropbox.com/oauth2/authorize?client_id={DROPBOX_KEY}&response_type=code\
         &code_challenge={challenge}&code_challenge_method=S256&token_access_type=offline"
    );
    (url, verifier)
}

/// Signs in with the code Dropbox showed, and keeps the account
pub async fn dropbox_finish(code: &str, verifier: &str) -> Result<(), String> {
    let (token, lasting) = dropbox_token(&[
        ("grant_type", "authorization_code"),
        ("code", code.trim()),
        ("code_verifier", verifier),
    ])
    .await?;
    let lasting = lasting.ok_or("Dropbox sent no lasting sign-in")?;
    let headers = vec![("Authorization".to_string(), format!("Bearer {token}"))];
    let answer = send("POST", &format!("{DROPBOX_API}/2/users/get_current_account"), &headers, None).await?;
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    let email = answer.json()?["email"].as_str().unwrap_or_default().to_string();
    let account = Account {
        id: glib::uuid_string_random().to_string(),
        service: Service::Dropbox,
        url: "https://www.dropbox.com".into(),
        user: email,
    };
    check_new(&account)?;
    store_secret(&account, &lasting).await?;
    LOGINS.with_borrow_mut(|logins| logins.insert(account.id.clone(), Login { headers, ..Login::default() }));
    keep_account(&account)
}

/// Every photo and video in the account, in all its folders
async fn list_dropbox(account: &Account) -> Result<Vec<Photo>, String> {
    let mut photos = Vec::new();
    let mut body = serde_json::json!({ "path": "", "recursive": true, "include_media_info": true, "limit": 2000 });
    let mut endpoint = "list_folder";
    loop {
        let text = body.to_string();
        let answer = request(
            account,
            "POST",
            &format!("{DROPBOX_API}/2/files/{endpoint}"),
            Some(("application/json", text.as_bytes())),
        )
        .await?;
        if answer.status >= 300 {
            return Err(failed(&answer));
        }
        let json = answer.json()?;
        for entry in json["entries"].as_array().ok_or("Unexpected answer")? {
            if entry[".tag"].as_str() != Some("file") {
                continue;
            }
            let (Some(id), Some(name)) = (entry["id"].as_str(), entry["name"].as_str()) else {
                continue;
            };
            let extension = name.rsplit_once('.').map(|(_, ext)| ext.to_lowercase()).unwrap_or_default();
            let video = matches!(extension.as_str(), "mp4" | "mov" | "m4v" | "mkv" | "webm" | "avi" | "3gp");
            let photo = matches!(
                extension.as_str(),
                "jpg" | "jpeg" | "png" | "heic" | "heif" | "webp" | "gif" | "tif" | "tiff" | "avif" | "jxl"
                    | "dng" | "cr2" | "cr3" | "nef" | "arw" | "orf" | "rw2" | "raf" | "bmp"
            );
            if !video && !photo {
                continue;
            }
            let media = &entry["media_info"]["metadata"];
            let utc = media["time_taken"]
                .as_str()
                .or(entry["client_modified"].as_str())
                .and_then(iso_seconds)
                .unwrap_or_default();
            let date = local_seconds(utc);
            let duration = media["duration"].as_u64().filter(|ms| *ms > 0).map(|ms| (ms / 1000).max(1) as u32);
            let folder = id.trim_start_matches("id:").replace('/', "_");
            photos.push(Photo {
                id: folder.clone(),
                name: file_name(name, &folder),
                source: id.to_string(),
                date,
                video,
                live: false,
                size: dimensions(&media["dimensions"]["width"], &media["dimensions"]["height"]),
                duration,
                location: location(&media["location"]["latitude"], &media["location"]["longitude"]),
                modified: entry["server_modified"].as_str().and_then(iso_seconds).unwrap_or(date),
                ..Photo::default()
            });
        }
        if json["has_more"].as_bool() != Some(true) {
            break;
        }
        body = serde_json::json!({ "cursor": json["cursor"] });
        endpoint = "list_folder/continue";
    }
    Ok(photos)
}

// Search and people, as the servers know them

/// Whether the service finds photos by what is in them and knows people
pub fn knows_people(service: Service) -> bool {
    matches!(service, Service::Immich | Service::PhotoPrism)
}

/// The folders of the photos in `ids` of `account`, as the library has them
fn folders(account: &Account, ids: impl IntoIterator<Item = String>) -> HashSet<PathBuf> {
    let dir = account.dir();
    ids.into_iter().map(|id| dir.join(id)).collect()
}

/// The ids of Immich's assets in a page of search results
fn immich_ids(json: &serde_json::Value) -> Vec<String> {
    json["assets"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|asset| asset["id"].as_str().map(str::to_string))
        .collect()
}

/// How many photos a search shows from each server, the closest first
const SEARCH_LIMIT: usize = 150;

/// Photos the servers find for `query`, by what is in them and by the names
/// of the people in them, as the folders of their paths
pub async fn search(query: &str) -> HashSet<PathBuf> {
    let query = query.trim();
    let mut found = HashSet::new();
    if query.chars().count() < 2 {
        return found;
    }
    for account in accounts() {
        let ids: Vec<String> = match account.service {
            Service::Immich => {
                let mut ids = Vec::new();
                let body = serde_json::json!({ "query": query, "page": 1, "size": SEARCH_LIMIT }).to_string();
                if let Ok(answer) = request(
                    &account,
                    "POST",
                    &format!("{}/api/search/smart", account.url),
                    Some(("application/json", body.as_bytes())),
                )
                .await
                    && answer.status < 300
                    && let Ok(json) = answer.json()
                {
                    ids.extend(immich_ids(&json));
                }
                // Photos of people with this name
                let address = format!(
                    "{}/api/search/person?name={}",
                    account.url,
                    glib::Uri::escape_string(query, None, false)
                );
                if let Ok(answer) = request(&account, "GET", &address, None).await
                    && answer.status < 300
                    && let Ok(json) = answer.json()
                {
                    for person in json.as_array().into_iter().flatten().take(5) {
                        if let Some(id) = person["id"].as_str() {
                            ids.extend(immich_person_ids(&account, id).await);
                        }
                    }
                }
                ids
            }
            Service::PhotoPrism => {
                let address = format!(
                    "{}/api/v1/photos?count={SEARCH_LIMIT}&merged=true&q={}",
                    account.url,
                    glib::Uri::escape_string(query, None, false)
                );
                match request(&account, "GET", &address, None).await {
                    Ok(answer) if answer.status < 300 => answer
                        .json()
                        .ok()
                        .and_then(|json| json.as_array().cloned())
                        .unwrap_or_default()
                        .iter()
                        .filter_map(|photo| photo["UID"].as_str().map(str::to_string))
                        .collect(),
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        };
        found.extend(folders(&account, ids));
    }
    found
}

async fn immich_person_ids(account: &Account, person: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for page in 1..=20 {
        let body = serde_json::json!({ "personIds": [person], "page": page, "size": 1000 }).to_string();
        let Ok(answer) = request(
            account,
            "POST",
            &format!("{}/api/search/metadata", account.url),
            Some(("application/json", body.as_bytes())),
        )
        .await
        else {
            break;
        };
        let Ok(json) = answer.json() else { break };
        let found = immich_ids(&json);
        let more = json["assets"]["nextPage"].as_str().is_some();
        ids.extend(found);
        if !more {
            break;
        }
    }
    ids
}

/// Someone a server recognised in the photos
#[derive(Debug, Clone, PartialEq)]
pub struct Person {
    pub account: String,
    pub id: String,
    pub name: String,
    /// PhotoPrism's picture of the face
    thumb: String,
}

impl Person {
    /// Unique among all accounts
    pub fn key(&self) -> String {
        format!("{}/{}", self.account, self.id)
    }
}

/// The people with a name on every server, most photos first where the
/// server says
pub async fn people() -> Vec<Person> {
    let mut people = Vec::new();
    for account in accounts() {
        match account.service {
            Service::Immich => {
                let address = format!("{}/api/people?withHidden=false&size=500", account.url);
                if let Ok(answer) = request(&account, "GET", &address, None).await
                    && answer.status < 300
                    && let Ok(json) = answer.json()
                {
                    for person in json["people"].as_array().into_iter().flatten() {
                        let (Some(id), Some(name)) = (person["id"].as_str(), person["name"].as_str()) else {
                            continue;
                        };
                        if name.trim().is_empty() || person["isHidden"].as_bool() == Some(true) {
                            continue;
                        }
                        people.push(Person {
                            account: account.id.clone(),
                            id: id.to_string(),
                            name: name.to_string(),
                            thumb: String::new(),
                        });
                    }
                }
            }
            Service::PhotoPrism => {
                let address = format!("{}/api/v1/subjects?type=person&count=500&order=count", account.url);
                if let Ok(answer) = request(&account, "GET", &address, None).await
                    && answer.status < 300
                    && let Ok(json) = answer.json()
                {
                    for person in json.as_array().into_iter().flatten() {
                        let (Some(id), Some(name)) = (person["UID"].as_str(), person["Name"].as_str()) else {
                            continue;
                        };
                        if name.trim().is_empty() || person["Hidden"].as_bool() == Some(true) {
                            continue;
                        }
                        people.push(Person {
                            account: account.id.clone(),
                            id: id.to_string(),
                            name: name.to_string(),
                            thumb: person["Thumb"].as_str().unwrap_or_default().to_string(),
                        });
                    }
                }
            }
            _ => {}
        }
    }
    people
}

/// The picture of `person`'s face
pub async fn face(person: &Person) -> Option<glib::Bytes> {
    let account = accounts().into_iter().find(|account| account.id == person.account)?;
    let address = match account.service {
        Service::Immich => format!("{}/api/people/{}/thumbnail", account.url, person.id),
        Service::PhotoPrism if !person.thumb.is_empty() => {
            let token = login(&account).await.ok()?.preview;
            format!("{}/api/v1/t/{}/{token}/tile_224", account.url, person.thumb)
        }
        _ => return None,
    };
    let answer = request(&account, "GET", &address, None).await.ok()?;
    (answer.status == 200).then_some(answer.body)
}

/// The photos `person` is in, as the folders of their paths
pub async fn person_photos(person: &Person) -> HashSet<PathBuf> {
    let Some(account) = accounts().into_iter().find(|account| account.id == person.account) else {
        return HashSet::new();
    };
    let ids = match account.service {
        Service::Immich => immich_person_ids(&account, &person.id).await,
        Service::PhotoPrism => {
            let mut ids = Vec::new();
            let mut offset = 0;
            loop {
                let address = format!(
                    "{}/api/v1/photos?count=1000&offset={offset}&subject={}",
                    account.url, person.id
                );
                let Ok(answer) = request(&account, "GET", &address, None).await else { break };
                let list = answer.json().ok().and_then(|json| json.as_array().cloned()).unwrap_or_default();
                ids.extend(list.iter().filter_map(|photo| photo["UID"].as_str().map(str::to_string)));
                if list.len() < 1000 {
                    break;
                }
                offset += list.len();
            }
            ids
        }
        _ => Vec::new(),
    };
    folders(&account, ids)
}

// Uploading

/// The folder or album uploads go to, on servers that have folders
const UPLOAD_FOLDER: &str = "Blick";

/// Whether photos can be sent to `account`
pub fn can_upload(account: &Account) -> bool {
    match account.service {
        // A server open to all has no user to upload as
        Service::PhotoPrism => !account.user.is_empty(),
        Service::Dropbox => dropbox_ready(),
        Service::Jellyfin | Service::Komga | Service::Kavita => false,
        _ => true,
    }
}

/// The accounts photos can be sent to
pub fn upload_accounts() -> Vec<Account> {
    accounts().into_iter().filter(can_upload).collect()
}

fn iso_time(seconds: i64) -> String {
    glib::DateTime::from_unix_utc(seconds)
        .ok()
        .and_then(|date| date.format_iso8601().ok())
        .map_or_else(|| "1970-01-01T00:00:00Z".to_string(), |date| date.to_string())
}

fn content_type(path: &Path) -> String {
    let (kind, _) = gio::content_type_guess(Some(path), None);
    gio::content_type_get_mime_type(&kind).map_or_else(|| "application/octet-stream".to_string(), |kind| kind.to_string())
}

/// A file's name, size and change time
fn file_facts(path: &Path) -> Result<(String, u64, i64), String> {
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).ok_or("Not a file")?;
    let meta = std::fs::metadata(path).map_err(|err| err.to_string())?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |time| time.as_secs() as i64);
    Ok((name, meta.len(), modified))
}

fn checksum_file(path: &Path, kind: glib::ChecksumType) -> Result<String, String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).map_err(|err| err.to_string())?;
    let mut checksum = glib::Checksum::new(kind).ok_or("No checksum")?;
    let mut buffer = vec![0; 1 << 20];
    loop {
        let read = file.read(&mut buffer).map_err(|err| err.to_string())?;
        if read == 0 {
            break;
        }
        checksum.update(&buffer[..read]);
    }
    checksum.string().ok_or_else(|| "No checksum".to_string())
}

/// A temporary file for a request's body
fn upload_temp() -> PathBuf {
    let dir = glib::user_cache_dir().join("blick").join("uploads");
    let _ = std::fs::create_dir_all(&dir);
    dir.join(glib::uuid_string_random().as_str())
}

/// A form of `fields` and the file at `path`, written to `out`; its type
fn write_form(fields: &[(&str, String)], field: &str, path: &Path, out: &Path) -> Result<String, String> {
    use std::io::Write;
    let boundary = format!("blick-{}", glib::uuid_string_random());
    let name = path.file_name().map(|name| name.to_string_lossy().replace('"', "_")).unwrap_or_default();
    let mut form = std::io::BufWriter::new(std::fs::File::create(out).map_err(|err| err.to_string())?);
    let mut write = || -> std::io::Result<()> {
        for (key, value) in fields {
            write!(form, "--{boundary}\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n{value}\r\n")?;
        }
        write!(
            form,
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{name}\"\r\nContent-Type: {}\r\n\r\n",
            content_type(path)
        )?;
        std::io::copy(&mut std::fs::File::open(path)?, &mut form)?;
        write!(form, "\r\n--{boundary}--\r\n")?;
        form.flush()
    };
    write().map_err(|err| err.to_string())?;
    Ok(format!("multipart/form-data; boundary={boundary}"))
}

/// Sends the file at `path` as the body of a request
async fn send_file(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    kind: &str,
    path: &Path,
) -> Result<Answer, String> {
    let message = trust::message(method, url)?;
    if let Some(request) = message.request_headers() {
        for (name, value) in headers {
            request.replace(name, value);
        }
    }
    let length = std::fs::metadata(path).map_err(|err| err.to_string())?.len();
    let stream = gio::File::for_path(path)
        .read_future(glib::Priority::DEFAULT)
        .await
        .map_err(|err| err.to_string())?;
    message.set_request_body(Some(kind), Some(&stream), length as isize);
    let body = session()
        .send_and_read_future(&message, glib::Priority::DEFAULT)
        .await
        .map_err(|err| err.to_string())?;
    Ok(Answer { status: message.status().into_glib() as u32, body })
}

/// [`send_file`] signed in to `account`, signing in again once if needed
async fn request_file(
    account: &Account,
    method: &str,
    url: &str,
    headers: &[(String, String)],
    kind: &str,
    path: &Path,
) -> Result<Answer, String> {
    let all = |login: &Login| [login.headers.clone(), headers.to_vec()].concat();
    let used = login(account).await?;
    let answer = send_file(method, url, &all(&used), kind, path).await?;
    if signed_out(account, answer.status) {
        forget_login(account, &used);
        return send_file(method, url, &all(&login(account).await?), kind, path).await;
    }
    Ok(answer)
}

/// Sends the photo or video at `path` to `account`, with `thumbnail`, a
/// small JPEG of it, for servers that want one. True when it was added,
/// false when the server already had it.
pub async fn upload(account: &Account, path: &Path, thumbnail: Option<PathBuf>) -> Result<bool, String> {
    // The file as it is now: changed while it is sent, it is sent again
    let line = backup_line(path).ok_or("The file is gone")?;
    // Sent already, or being sent right now
    let key = (account.id.clone(), path.to_path_buf());
    if backed_up(account).contains(&line) || !SENDING.with_borrow_mut(|sending| sending.insert(key.clone())) {
        return Ok(false);
    }
    let added = send_upload(account, path, thumbnail).await;
    SENDING.with_borrow_mut(|sending| sending.remove(&key));
    let added = added?;
    remember_backed_up(account, &line)?;
    Ok(added)
}

async fn send_upload(account: &Account, path: &Path, thumbnail: Option<PathBuf>) -> Result<bool, String> {
    match account.service {
        Service::Immich => upload_immich(account, path).await,
        Service::Nextcloud | Service::WebDav => files::put_webdav(account, &upload_folder(account), path).await,
        Service::S3 => files::upload_s3(account, path).await,
        Service::Jellyfin | Service::Komga | Service::Kavita => Err("Files cannot be sent to this service".into()),
        Service::PhotoPrism => upload_photoprism(account, path).await,
        Service::Ente => upload_ente(account, path, thumbnail).await,
        Service::Dropbox => upload_dropbox(account, path).await,
    }
}

async fn upload_immich(account: &Account, path: &Path) -> Result<bool, String> {
    let (name, size, modified) = file_facts(path)?;
    let owned = path.to_owned();
    let out = upload_temp();
    let form_out = out.clone();
    let form = gio::spawn_blocking(move || -> Result<(String, String), String> {
        let checksum = checksum_file(&owned, glib::ChecksumType::Sha1)?;
        let time = iso_time(modified);
        let fields = [
            ("deviceAssetId", format!("{name}-{size}-{modified}")),
            ("deviceId", "Blick".to_string()),
            ("fileCreatedAt", time.clone()),
            ("fileModifiedAt", time),
            ("filename", name),
        ];
        let kind = write_form(&fields, "assetData", &owned, &form_out)?;
        Ok((checksum, kind))
    })
    .await
    .unwrap_or_else(|_| Err("Could not read the file".to_string()));
    let answer = match form {
        Ok((checksum, kind)) => {
            let headers = [("x-immich-checksum".to_string(), checksum)];
            request_file(account, "POST", &format!("{}/api/assets", account.url), &headers, &kind, &out).await
        }
        Err(err) => Err(err),
    };
    let _ = std::fs::remove_file(&out);
    let answer = answer?;
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    Ok(answer.json().ok().and_then(|json| json["status"].as_str().map(str::to_string)).as_deref() != Some("duplicate"))
}

/// The folder uploads go to on a WebDAV server, without a slash at the end
fn upload_folder(account: &Account) -> String {
    if account.service == Service::Nextcloud {
        let user = glib::Uri::escape_string(&account.user, None, false);
        return format!("{}/remote.php/dav/files/{user}/{UPLOAD_FOLDER}", account.url);
    }
    format!("{}/{UPLOAD_FOLDER}", account.url)
}

async fn upload_photoprism(account: &Account, path: &Path) -> Result<bool, String> {
    let user = login(account).await?.user;
    if user.is_empty() {
        return Err("Sign in to PhotoPrism with a user to upload".to_string());
    }
    let token = glib::uuid_string_random().replace('-', "")[..10].to_string();
    let url = format!("{}/api/v1/users/{user}/upload/{token}", account.url);
    let owned = path.to_owned();
    let out = upload_temp();
    let form_out = out.clone();
    let kind = gio::spawn_blocking(move || write_form(&[], "files", &owned, &form_out))
        .await
        .unwrap_or_else(|_| Err("Could not read the file".to_string()));
    let answer = match kind {
        Ok(kind) => request_file(account, "POST", &url, &[], &kind, &out).await,
        Err(err) => Err(err),
    };
    let _ = std::fs::remove_file(&out);
    let answer = answer?;
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    // Imports what was sent; the same photo twice is kept once
    let answer = request(account, "PUT", &url, Some(("application/json", br#"{"albums":[]}"#))).await?;
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    Ok(true)
}

async fn upload_dropbox(account: &Account, path: &Path) -> Result<bool, String> {
    let (name, size, _) = file_facts(path)?;
    let arg = serde_json::json!({
        "path": format!("/{UPLOAD_FOLDER}/{name}"),
        "mode": "add",
        "autorename": true,
        "mute": true,
    });
    // Dropbox takes at most 150 MB at once; larger files go in parts
    if size > DROPBOX_PART as u64 {
        return upload_dropbox_parts(account, path, size, arg).await;
    }
    let headers = [("Dropbox-API-Arg".to_string(), dropbox_arg(&arg))];
    let answer = request_file(
        account,
        "POST",
        "https://content.dropboxapi.com/2/files/upload",
        &headers,
        "application/octet-stream",
        path,
    )
    .await?;
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    Ok(true)
}

/// Size of the parts a large file is sent to Dropbox in
const DROPBOX_PART: usize = 64 << 20;

/// Sends a file larger than a part: an upload session, each part added to
/// it in turn, then the file made from them as `commit` says
async fn upload_dropbox_parts(account: &Account, path: &Path, size: u64, commit: serde_json::Value) -> Result<bool, String> {
    const CONTENT: &str = "https://content.dropboxapi.com/2/files/upload_session";
    let answer = dropbox_part(account, &format!("{CONTENT}/start"), &serde_json::json!({ "close": false }), Vec::new()).await?;
    let session = answer.json()?["session_id"].as_str().ok_or("Dropbox sent no upload session")?.to_string();
    let mut offset = 0u64;
    while offset < size {
        let (source, from) = (path.to_path_buf(), offset);
        let part = gio::spawn_blocking(move || -> std::io::Result<Vec<u8>> {
            use std::io::{Read, Seek};
            let mut file = std::fs::File::open(source)?;
            file.seek(std::io::SeekFrom::Start(from))?;
            let mut part = Vec::with_capacity(DROPBOX_PART);
            file.take(DROPBOX_PART as u64).read_to_end(&mut part)?;
            Ok(part)
        })
        .await
        .map_err(|_| "Could not read the file".to_string())?
        .map_err(|err| err.to_string())?;
        // Changed while it was sent: sent again the next time
        if part.is_empty() {
            return Err("The file became shorter while it was sent".into());
        }
        let length = part.len() as u64;
        let cursor = serde_json::json!({ "cursor": { "session_id": session, "offset": offset }, "close": false });
        dropbox_part(account, &format!("{CONTENT}/append_v2"), &cursor, part).await?;
        offset += length;
    }
    let finish = serde_json::json!({ "cursor": { "session_id": session, "offset": offset }, "commit": commit });
    dropbox_part(account, &format!("{CONTENT}/finish"), &finish, Vec::new()).await?;
    Ok(true)
}

/// One request of an upload session, signed in again when the sign-in ran
/// out
async fn dropbox_part(account: &Account, url: &str, arg: &serde_json::Value, bytes: Vec<u8>) -> Result<Answer, String> {
    let with_arg = |login: &Login| [login.headers.clone(), vec![("Dropbox-API-Arg".to_string(), dropbox_arg(arg))]].concat();
    let body = Some(("application/octet-stream", bytes.as_slice()));
    let used = login(account).await?;
    let mut answer = send("POST", url, &with_arg(&used), body).await?;
    if signed_out(account, answer.status) {
        forget_login(account, &used);
        answer = send("POST", url, &with_arg(&login(account).await?), body).await?;
    }
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    Ok(answer)
}

/// JSON for a Dropbox header, with only ASCII in it
fn dropbox_arg(arg: &serde_json::Value) -> String {
    arg.to_string()
        .chars()
        .map(|c| {
            if c.is_ascii() {
                c.to_string()
            } else {
                c.encode_utf16(&mut [0; 2]).iter().map(|unit| format!("\\u{unit:04x}")).collect()
            }
        })
        .collect()
}

fn b64(bytes: &[u8]) -> String {
    glib::base64_encode(bytes).to_string()
}

fn random_bytes(count: usize) -> Vec<u8> {
    let mut bytes = vec![0; count];
    dryoc::rng::copy_randombytes(&mut bytes);
    bytes
}

/// `message` locked with `key`, and the nonce
fn seal_box(message: &[u8], key: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    use dryoc::classic::crypto_secretbox::crypto_secretbox_easy;
    let nonce: [u8; 24] = random_bytes(24).try_into().ok()?;
    let key: &[u8; 32] = key.try_into().ok()?;
    let mut cipher = vec![0; message.len() + 16];
    crypto_secretbox_easy(&mut cipher, message, &nonce, key).ok()?;
    Some((cipher, nonce.to_vec()))
}

/// `message` locked with `key` as one piece, and the stream's header
fn seal_stream(message: &[u8], key: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    use dryoc::classic::crypto_secretstream_xchacha20poly1305::*;
    use dryoc::constants::*;
    let mut state = State::new();
    let mut header = Header::default();
    crypto_secretstream_xchacha20poly1305_init_push(&mut state, &mut header, key.try_into().ok()?);
    let mut cipher = vec![0; message.len() + 17];
    crypto_secretstream_xchacha20poly1305_push(&mut state, &mut cipher, message, None, CRYPTO_SECRETSTREAM_XCHACHA20POLY1305_TAG_FINAL)
        .ok()?;
    Some((cipher, header.to_vec()))
}

/// The file at `path` locked with `key` into `out`, as Ente's apps do;
/// the header, the locked size, its MD5 and the file's own hash
fn seal_file(path: &Path, key: &[u8], out: &Path) -> Result<(Vec<u8>, u64, String, String), String> {
    use dryoc::classic::crypto_generichash::*;
    use dryoc::classic::crypto_secretstream_xchacha20poly1305::*;
    use dryoc::constants::*;
    use std::io::{Read, Write};
    let error = |err: std::io::Error| err.to_string();
    let chunk = ENTE_CHUNK - 17;
    let mut file = std::fs::File::open(path).map_err(error)?;
    let mut form = std::io::BufWriter::new(std::fs::File::create(out).map_err(error)?);
    let key: &[u8; 32] = key.try_into().map_err(|_| "Bad key")?;
    let mut state = State::new();
    let mut header = Header::default();
    crypto_secretstream_xchacha20poly1305_init_push(&mut state, &mut header, key);
    let mut md5 = glib::Checksum::new(glib::ChecksumType::Md5).ok_or("No checksum")?;
    let mut hash = crypto_generichash_init(None, CRYPTO_GENERICHASH_BYTES_MAX).map_err(|err| err.to_string())?;
    let read_chunk = |file: &mut std::fs::File| -> std::io::Result<Vec<u8>> {
        let mut buffer = Vec::with_capacity(chunk);
        Read::by_ref(file).take(chunk as u64).read_to_end(&mut buffer)?;
        Ok(buffer)
    };
    let mut current = read_chunk(&mut file).map_err(error)?;
    let mut size = 0;
    loop {
        let next = if current.len() == chunk { read_chunk(&mut file).map_err(error)? } else { Vec::new() };
        let last = next.is_empty();
        crypto_generichash_update(&mut hash, &current);
        let tag = if last {
            CRYPTO_SECRETSTREAM_XCHACHA20POLY1305_TAG_FINAL
        } else {
            CRYPTO_SECRETSTREAM_XCHACHA20POLY1305_TAG_MESSAGE
        };
        let mut cipher = vec![0; current.len() + 17];
        crypto_secretstream_xchacha20poly1305_push(&mut state, &mut cipher, &current, None, tag)
            .map_err(|err| err.to_string())?;
        md5.update(&cipher);
        form.write_all(&cipher).map_err(error)?;
        size += cipher.len() as u64;
        if last {
            break;
        }
        current = next;
    }
    form.flush().map_err(error)?;
    let mut digest = vec![0; CRYPTO_GENERICHASH_BYTES_MAX];
    crypto_generichash_final(hash, &mut digest).map_err(|err| err.to_string())?;
    let md5 = md5_base64(md5);
    Ok((header.to_vec(), size, md5, glib::base64_encode(&digest).to_string()))
}

fn md5_base64(checksum: glib::Checksum) -> String {
    let hex = checksum.string().unwrap_or_default();
    let bytes: Vec<u8> = (0..hex.len() / 2).filter_map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()).collect();
    glib::base64_encode(&bytes).to_string()
}

/// A small JPEG of the photo at `path`, or a grey one
fn ente_thumbnail(path: &Path, thumbnail: Option<PathBuf>) -> Vec<u8> {
    use gtk::gdk_pixbuf::Pixbuf;
    if let Some(bytes) = thumbnail.and_then(|thumbnail| std::fs::read(thumbnail).ok()) {
        return bytes;
    }
    let pixbuf = Pixbuf::from_file_at_scale(path, 720, 720, true)
        .ok()
        .and_then(|pixbuf| pixbuf.apply_embedded_orientation())
        .or_else(|| {
            let pixbuf = Pixbuf::new(gtk::gdk_pixbuf::Colorspace::Rgb, false, 8, 16, 16)?;
            pixbuf.fill(0x808080ff);
            Some(pixbuf)
        });
    pixbuf
        .and_then(|pixbuf| pixbuf.save_to_bufferv("jpeg", &[("quality", "85")]).ok())
        .unwrap_or_default()
}

/// An album on Ente for uploads: its id and key, and the hashes of what is
/// in it, so nothing is sent twice
#[derive(Clone)]
struct EnteAlbum {
    id: i64,
    key: Vec<u8>,
    hashes: Rc<RefCell<HashSet<String>>>,
}

/// Ente's album for uploads, made the first time, for the account's `user`
/// and `master` key
async fn ente_album(account: &Account, user: i64, master: &[u8]) -> Result<EnteAlbum, String> {
    if let Some(album) = ENTE_ALBUMS.with_borrow(|albums| albums.get(&account.id).cloned()) {
        return Ok(album);
    }
    let answer = request(account, "GET", &format!("{}/collections/v2?sinceTime=0", account.url), None).await?;
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    let collections = answer.json()?["collections"].as_array().cloned().unwrap_or_default();
    let found = collections.iter().find_map(|collection| {
        if collection["isDeleted"].as_bool() == Some(true)
            || collection["owner"]["id"].as_i64() != Some(user)
            || collection["type"].as_str() != Some("album")
        {
            return None;
        }
        let key = open_box(
            &unbase64(collection["encryptedKey"].as_str()?),
            &unbase64(collection["keyDecryptionNonce"].as_str()?),
            master,
        )?;
        let name = open_box(
            &unbase64(collection["encryptedName"].as_str()?),
            &unbase64(collection["nameDecryptionNonce"].as_str()?),
            &key,
        )?;
        (name == UPLOAD_FOLDER.as_bytes()).then(|| (collection["id"].as_i64().unwrap_or_default(), key))
    });
    let album = match found {
        Some((id, key)) => {
            let album_key = key.clone();
            let hashes = ente_files(account, id, move |file| ente_hash(file, &album_key)).await?;
            EnteAlbum { id, key, hashes: Rc::new(RefCell::new(hashes.into_iter().collect())) }
        }
        None => {
            let key = random_bytes(32);
            let (locked_key, key_nonce) = seal_box(&key, master).ok_or("Could not lock the album")?;
            let (name, name_nonce) = seal_box(UPLOAD_FOLDER.as_bytes(), &key).ok_or("Could not lock the album")?;
            let body = serde_json::json!({
                "encryptedKey": b64(&locked_key),
                "keyDecryptionNonce": b64(&key_nonce),
                "encryptedName": b64(&name),
                "nameDecryptionNonce": b64(&name_nonce),
                "type": "album",
                "attributes": {},
            })
            .to_string();
            let answer = request(
                account,
                "POST",
                &format!("{}/collections", account.url),
                Some(("application/json", body.as_bytes())),
            )
            .await?;
            if answer.status >= 300 {
                return Err(failed(&answer));
            }
            let json = answer.json()?;
            let id = json["collection"]["id"].as_i64().or(json["id"].as_i64()).ok_or("No album made")?;
            EnteAlbum { id, key, hashes: Rc::default() }
        }
    };
    ENTE_ALBUMS.with_borrow_mut(|albums| albums.insert(account.id.clone(), album.clone()));
    Ok(album)
}

/// Asks Ente where to put `size` bytes, and puts the file at `path` there
async fn ente_put(account: &Account, path: &Path, size: u64, md5: &str) -> Result<String, String> {
    let body = serde_json::json!({ "contentLength": size, "contentMD5": md5 }).to_string();
    let answer = request(
        account,
        "POST",
        &format!("{}/files/upload-url", account.url),
        Some(("application/json", body.as_bytes())),
    )
    .await?;
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    let json = answer.json()?;
    let (Some(url), Some(key)) = (json["url"].as_str(), json["objectKey"].as_str()) else {
        return Err("No place to upload to".to_string());
    };
    let headers = [("Content-MD5".to_string(), md5.to_string())];
    let answer = send_file("PUT", url, &headers, "application/octet-stream", path).await?;
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    Ok(key.to_string())
}

async fn upload_ente(account: &Account, path: &Path, thumbnail: Option<PathBuf>) -> Result<bool, String> {
    login(account).await?;
    let (name, _, modified) = file_facts(path)?;
    let (master, user) = ENTE_KEYS
        .with_borrow(|all| all.get(&account.id).map(|keys| (keys.master.clone(), keys.user)))
        .ok_or("Sign in to Ente again")?;
    let album = ente_album(account, user, &master).await?;
    let video = content_type(path).starts_with("video/");
    let file_key = random_bytes(32);
    let owned = path.to_owned();
    let locked = upload_temp();
    let thumb = upload_temp();
    let (locked_out, thumb_out, key) = (locked.clone(), thumb.clone(), file_key.clone());
    let sealed = gio::spawn_blocking(move || -> Result<_, String> {
        let file = seal_file(&owned, &key, &locked_out)?;
        let (bytes, header) = seal_stream(&ente_thumbnail(&owned, thumbnail), &key).ok_or("Could not lock the preview")?;
        let mut md5 = glib::Checksum::new(glib::ChecksumType::Md5).ok_or("No checksum")?;
        md5.update(&bytes);
        std::fs::write(&thumb_out, &bytes).map_err(|err| err.to_string())?;
        Ok((file, (header, bytes.len() as u64, md5_base64(md5))))
    })
    .await
    .map_err(|_| "Could not read the file".to_string())?;
    let owned = path.to_owned();
    let taken = gio::spawn_blocking(move || photo_time(&owned)).await.ok().flatten();
    let result = async {
        let ((file_header, file_size, file_md5, hash), (thumb_header, thumb_size, thumb_md5)) = sealed?;
        if album.hashes.borrow().contains(&hash) {
            return Ok(false);
        }
        let file_object = ente_put(account, &locked, file_size, &file_md5).await?;
        let thumb_object = ente_put(account, &thumb, thumb_size, &thumb_md5).await?;
        let micros = modified * 1_000_000;
        let metadata = serde_json::json!({
            "fileType": if video { 1 } else { 0 },
            "title": name,
            "creationTime": taken.map_or(micros, |seconds| seconds * 1_000_000),
            "modificationTime": micros,
            "hash": hash,
        })
        .to_string();
        let (metadata, metadata_header) = seal_stream(metadata.as_bytes(), &file_key).ok_or("Could not lock the details")?;
        let (locked_key, key_nonce) = seal_box(&file_key, &album.key).ok_or("Could not lock the file")?;
        let body = serde_json::json!({
            "collectionID": album.id,
            "encryptedKey": b64(&locked_key),
            "keyDecryptionNonce": b64(&key_nonce),
            "file": { "objectKey": file_object, "decryptionHeader": b64(&file_header), "size": file_size },
            "thumbnail": { "objectKey": thumb_object, "decryptionHeader": b64(&thumb_header), "size": thumb_size },
            "metadata": { "encryptedData": b64(&metadata), "decryptionHeader": b64(&metadata_header) },
        })
        .to_string();
        let answer =
            request(account, "POST", &format!("{}/files", account.url), Some(("application/json", body.as_bytes())))
                .await?;
        if answer.status >= 300 {
            // The album may be gone; it is looked for again the next time
            ENTE_ALBUMS.with_borrow_mut(|albums| albums.remove(&account.id));
            return Err(failed(&answer));
        }
        album.hashes.borrow_mut().insert(hash);
        Ok(true)
    }
    .await;
    let _ = std::fs::remove_file(&locked);
    let _ = std::fs::remove_file(&thumb);
    result
}

/// When the photo at `path` was taken, in seconds since 1970, from the
/// library's index
fn photo_time(path: &Path) -> Option<i64> {
    crate::library::cached()
        .into_iter()
        .find(|item| item.path == path)
        .map(|item| {
            // The library keeps local time
            glib::DateTime::from_unix_utc(item.date)
                .ok()
                .and_then(|date| {
                    glib::DateTime::from_local(date.year(), date.month(), date.day_of_month(), date.hour(), date.minute(), f64::from(date.second())).ok()
                })
                .map_or(item.date, |date| date.to_unix())
        })
}

// Backing up

/// How the backup is going
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Backup {
    pub running: bool,
    pub done: usize,
    pub total: usize,
    pub failed: usize,
    /// Why it stopped or waits, if it did
    pub problem: Option<String>,
}

/// The account backups go to
pub fn backup_account() -> Option<Account> {
    let id = gio::Settings::new(config::APP_ID).string("backup-account");
    accounts().into_iter().find(|account| account.id == id.as_str() && can_upload(account))
}

pub fn backup_state() -> Backup {
    BACKUP.with_borrow(Clone::clone)
}

/// Calls `callback` when the backup moves on, until it returns `Break`
pub fn connect_backup(callback: impl Fn() -> glib::ControlFlow + 'static) {
    BACKUP_LISTENERS.with_borrow_mut(|listeners| listeners.push(Rc::new(callback)));
}

fn set_backup(change: impl FnOnce(&mut Backup)) {
    BACKUP.with_borrow_mut(change);
    tell(&BACKUP_LISTENERS);
}

fn backed_up_path(account: &Account) -> PathBuf {
    glib::user_data_dir().join("blick").join("backup").join(format!("{}.tsv", account.id))
}

/// A line naming a file as it is now
fn backup_line(path: &Path) -> Option<String> {
    let (_, size, modified) = file_facts(path).ok()?;
    Some(format!("{}\t{size}\t{modified}", path.to_string_lossy().replace(['\t', '\n', '\r'], " ")))
}

/// The files sent, as [`backup_line`] names them
fn backed_up(account: &Account) -> HashSet<String> {
    std::fs::read_to_string(backed_up_path(account))
        .map(|text| text.lines().map(|line| line.splitn(4, '\t').take(3).collect::<Vec<_>>().join("\t")).collect())
        .unwrap_or_default()
}

/// The files here sent to the account with id `account` from Blick, and
/// when, in local seconds since 1970
pub fn uploaded(account: &str) -> HashMap<PathBuf, i64> {
    let file = glib::user_data_dir().join("blick").join("backup").join(format!("{account}.tsv"));
    std::fs::read_to_string(file)
        .map(|text| {
            text.lines()
                .filter_map(|line| {
                    let parts: Vec<&str> = line.split('\t').collect();
                    Some((PathBuf::from(parts.first()?), local_seconds(parts.get(3)?.parse().ok()?)))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The account a cloud photo at `path` belongs to
pub fn account_of(path: &Path) -> Option<String> {
    let rest = path.strip_prefix(root()).ok()?;
    rest.components().next().map(|part| part.as_os_str().to_string_lossy().into_owned())
}

/// Keeps that the file named by `line` was sent. An error when it cannot,
/// or it would be sent again and again.
fn remember_backed_up(account: &Account, line: &str) -> Result<(), String> {
    use std::io::Write;
    let file = backed_up_path(account);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // With when it was sent
    let now = glib::real_time() / 1_000_000;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .and_then(|mut file| writeln!(file, "{line}\t{now}"))
        .map_err(|err| err.to_string())
}

/// Whether `account`'s server answers and takes the sign-in
async fn check_server(account: &Account) -> Result<(), String> {
    login(account).await?;
    let answer = match account.service {
        Service::Ente => {
            let now = glib::real_time();
            request(account, "GET", &format!("{}/collections/v2?sinceTime={now}", account.url), None).await?
        }
        Service::Dropbox => {
            request(account, "POST", &format!("{DROPBOX_API}/2/users/get_current_account"), None).await?
        }
        _ => return list_first(account).await,
    };
    if answer.status >= 300 { Err(failed(&answer)) } else { Ok(()) }
}

/// Seconds until a backup that could not finish is tried again
const RETRY: u32 = 600;

/// Tries `paths` again in a while, when the server or the network may be back
fn back_up_later(paths: Vec<(PathBuf, Option<PathBuf>)>) {
    if BACKUP_LATER.replace(true) {
        return;
    }
    glib::timeout_add_seconds_local_once(RETRY, move || {
        BACKUP_LATER.set(false);
        glib::spawn_future_local(back_up(paths));
    });
}

/// Sends the files in `paths` the backup account does not have yet, each
/// with its thumbnail if any, unless a backup is running already
pub async fn back_up(paths: Vec<(PathBuf, Option<PathBuf>)>) {
    let Some(account) = backup_account() else {
        return;
    };
    // One at a time; the newest ask is looked at when it is done
    if BACKUP.with_borrow(|backup| backup.running) {
        BACKUP_AGAIN.with_borrow_mut(|again| *again = Some(paths));
        return;
    }
    const METERED: &str = "Waits for a network that is not metered";
    let network = gio::NetworkMonitor::default();
    if network.is_network_metered() {
        set_backup(|backup| *backup = Backup { problem: Some(METERED.to_string()), ..Backup::default() });
        back_up_later(paths);
        return;
    }
    set_backup(|backup| *backup = Backup { running: true, ..Backup::default() });
    // Bodies left by a run that was stopped
    if SENDING.with_borrow(HashSet::is_empty) {
        let _ = std::fs::remove_dir_all(glib::user_cache_dir().join("blick").join("uploads"));
    }
    let done = backed_up(&account);
    let all = paths.clone();
    let todo: Vec<_> = gio::spawn_blocking(move || {
        paths
            .into_iter()
            .filter(|(path, _)| !is_remote(path) && backup_line(path).is_some_and(|line| !done.contains(&line)))
            .collect()
    })
    .await
    .unwrap_or_default();
    set_backup(|backup| *backup = Backup { running: true, total: todo.len(), ..Backup::default() });
    let mut added = 0;
    for (path, thumbnail) in todo {
        // Turned off, or moved to another account, meanwhile
        if backup_account().as_ref() != Some(&account) {
            set_backup(|backup| *backup = Backup { running: true, ..Backup::default() });
            break;
        }
        if network.is_network_metered() {
            set_backup(|backup| {
                *backup = Backup { running: true, problem: Some(METERED.to_string()), ..Backup::default() }
            });
            break;
        }
        match upload(&account, &path, thumbnail).await {
            Ok(new) => {
                added += usize::from(new);
                set_backup(|backup| backup.done += 1);
            }
            Err(err) => {
                // Deleted or moved here before its turn
                if !path.exists() {
                    set_backup(|backup| backup.done += 1);
                    continue;
                }
                tracing::warn!("Could not back up {}: {err}", path.display());
                // The server is away or signed out: the others would fail too
                if let Err(err) = check_server(&account).await {
                    set_backup(|backup| {
                        backup.failed = backup.total - backup.done;
                        backup.problem = Some(err);
                    });
                    break;
                }
                set_backup(|backup| {
                    backup.failed += 1;
                    backup.problem = Some(err);
                });
            }
        }
    }
    set_backup(|backup| backup.running = false);
    if added > 0 {
        refresh();
    }
    if let Some(paths) = BACKUP_AGAIN.take() {
        glib::spawn_future_local(Box::pin(back_up(paths)));
    } else if BACKUP.with_borrow(|backup| backup.problem.is_some()) {
        back_up_later(all);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_stay_in_the_account() {
        assert!(safe_id("a1b2-c3"));
        for id in ["", "..", "../x", "/etc", "a/b", "a\\b", "a\tb", "a\nb", ".download"] {
            assert!(!safe_id(id), "{id:?}");
        }
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(file_name("../../x.jpg", "7"), "x.jpg");
        assert_eq!(file_name("..", "7"), "7.jpg");
        assert_eq!(file_name("a\tb.png", "7"), "a_b.png");
        assert_eq!(file_name(&format!("{}.heic", "x".repeat(300)), "7"), "7.heic");
    }

    #[test]
    fn origins() {
        assert_eq!(origin("https://cloud.example.com/sub"), "https://cloud.example.com");
        assert_eq!(origin("http://[::1]:8080/x"), "http://[::1]:8080");
    }

    #[test]
    fn tokens_are_renewed() {
        let used = Login { download: "old".into(), preview: "seen".into(), ..Login::default() };
        let new = Login { download: "new".into(), preview: "next".into(), ..Login::default() };
        assert_eq!(with_new_tokens("https://x/api/v1/dl/abc?t=old", &used, &new), "https://x/api/v1/dl/abc?t=new");
        assert_eq!(
            with_new_tokens("https://x/api/v1/t/abc/seen/fit_1280", &used, &new),
            "https://x/api/v1/t/abc/next/fit_1280"
        );
    }

    #[test]
    fn ente_files_open_again() {
        let dir = std::env::temp_dir().join(format!("blick-test-{}", glib::uuid_string_random()));
        std::fs::create_dir_all(&dir).unwrap();
        // One piece, exactly one, and two
        for size in [10, ENTE_CHUNK - 17, ENTE_CHUNK + 5] {
            let data: Vec<u8> = (0..size).map(|n| (n % 251) as u8).collect();
            let (plain, locked) = (dir.join("plain"), dir.join("locked"));
            std::fs::write(&plain, &data).unwrap();
            let key = random_bytes(32);
            let (header, length, _, _) = seal_file(&plain, &key, &locked).unwrap();
            let cipher = std::fs::read(&locked).unwrap();
            assert_eq!(cipher.len() as u64, length);
            assert!(open_stream(&cipher, &header, &key).unwrap() == data);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hidden_in_ente_stays_hidden() {
        let album_key = random_bytes(32);
        let file_key = random_bytes(32);
        let locked = |json: serde_json::Value, key: &[u8]| {
            let (data, header) = seal_stream(json.to_string().as_bytes(), key).unwrap();
            (b64(&data), b64(&header))
        };
        let (key, nonce) = seal_box(&file_key, &album_key).unwrap();
        let (metadata, metadata_header) = locked(serde_json::json!({ "title": "a.jpg", "hash": "abc" }), &file_key);
        let file = |visibility: i64| {
            let (data, header) = locked(serde_json::json!({ "visibility": visibility }), &file_key);
            serde_json::json!({
                "id": 5, "updationTime": 1, "encryptedKey": b64(&key), "keyDecryptionNonce": b64(&nonce),
                "file": { "decryptionHeader": "" }, "thumbnail": { "decryptionHeader": "" },
                "metadata": { "encryptedData": metadata, "decryptionHeader": metadata_header },
                "magicMetadata": { "data": data, "header": header },
            })
        };
        assert_eq!(ente_photo(&file(0), &album_key).unwrap().1.name, "a.jpg");
        assert!(ente_photo(&file(2), &album_key).is_none());
        assert_eq!(ente_hash(&file(0), &album_key).as_deref(), Some("abc"));
    }
}
