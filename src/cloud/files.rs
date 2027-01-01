// Copyright (c) 2026 Blick contributors
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Plain storage: any WebDAV folder, and buckets that speak S3. Neither
//! knows about photos, so dates come from file names or else the files.

use super::*;

/// The time in names such as IMG_20240131_142530.jpg, 2024-01-31 14.25.30.png
/// or PXL_20240131_142530123.jpg
pub(super) fn date_in_name(name: &str) -> Option<i64> {
    let digits: String = name.chars().filter(|c| !matches!(c, '-' | '_' | '.' | ' ' | ':')).collect();
    let bytes = digits.as_bytes();
    (0..bytes.len().saturating_sub(7)).find_map(|at| {
        // A number of its own, not the middle of a longer one
        if at > 0 && bytes[at - 1].is_ascii_digit() || !bytes[at..at + 8].iter().all(u8::is_ascii_digit) {
            return None;
        }
        let date = chrono::NaiveDate::parse_from_str(&digits[at..at + 8], "%Y%m%d").ok()?;
        if !(1970..2100).contains(&chrono::Datelike::year(&date)) {
            return None;
        }
        let time = digits
            .get(at + 8..at + 14)
            .and_then(|time| chrono::NaiveTime::parse_from_str(time, "%H%M%S").ok())
            .unwrap_or_default();
        Some(date.and_time(time).and_utc().timestamp())
    })
}

/// A file in plain storage, when it is one the library shows
fn photo(source: &str, name: &str, modified: i64) -> Option<Photo> {
    if !crate::library::is_shown(Path::new(source)) {
        return None;
    }
    let id = glib::compute_checksum_for_string(glib::ChecksumType::Sha1, source)?.to_string();
    let extension = name.rsplit('.').next().unwrap_or_default().to_lowercase();
    Some(Photo {
        name: file_name(name, &id),
        id,
        source: source.to_string(),
        date: date_in_name(name).unwrap_or_else(|| local_seconds(modified)),
        video: crate::library::VIDEO_EXTENSIONS.contains(&extension.as_str()),
        modified,
        ..Photo::default()
    })
}

// WebDAV

fn unescaped(text: &str) -> String {
    glib::Uri::unescape_string(text, None::<&str>).map_or_else(|| text.to_string(), |text| text.to_string())
}

/// The path part of `url`, ending in a slash
fn url_path(url: &str) -> String {
    let path = glib::Uri::parse(url, glib::UriFlags::ENCODED).map(|uri| uri.path().to_string()).unwrap_or_default();
    format!("{}/", path.trim_end_matches('/'))
}

/// One entry of a WebDAV folder
pub(super) struct Entry {
    pub href: String,
    pub name: String,
    pub folder: bool,
    pub size: Option<u64>,
    pub modified: i64,
}

/// What is in the WebDAV folder at `path`, a path on the server
pub(super) async fn folder(account: &Account, path: &str) -> Result<Vec<Entry>, String> {
    const BODY: &[u8] = br#"<?xml version="1.0"?><d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/><d:getlastmodified/></d:prop></d:propfind>"#;
    let mut headers = login(account).await?.headers;
    headers.push(("Depth".into(), "1".into()));
    let url = format!("{}{path}", origin(&account.url));
    let answer = send("PROPFIND", &url, &headers, Some(("application/xml", BODY))).await?;
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    let text = answer.text();
    if !text.contains("multistatus") {
        return Err("This address is not a WebDAV folder".into());
    }
    let own = unescaped(path);
    Ok(text
        .split("response>")
        .filter_map(|response| {
            // A full address on some servers, only the path on others
            let href = unescape(element(response, "href")?.trim());
            let href = href.strip_prefix(&origin(&account.url)).unwrap_or(&href).to_string();
            let plain = unescaped(&href);
            if plain.trim_end_matches('/') == own.trim_end_matches('/') {
                return None;
            }
            let collection = response.contains(":collection") || response.contains("<collection");
            Some(Entry {
                name: plain.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_string(),
                folder: collection || href.ends_with('/'),
                size: element(response, "getcontentlength").and_then(|size| size.trim().parse().ok()),
                modified: element(response, "getlastmodified")
                    .and_then(|date| chrono::DateTime::parse_from_rfc2822(date.trim()).ok())
                    .map_or(0, |date| date.timestamp()),
                href,
            })
        })
        .collect())
}

pub(super) async fn list_webdav(account: &Account) -> Result<Vec<Photo>, String> {
    let root = url_path(&account.url);
    let mut photos = Vec::new();
    let mut waiting = vec![root.clone()];
    let mut seen = HashSet::new();
    while let Some(path) = waiting.pop() {
        // Only down from the folder given, and each once
        if !path.starts_with(&root) || !seen.insert(path.clone()) || seen.len() > 20_000 {
            continue;
        }
        for entry in folder(account, &path).await? {
            if entry.name.starts_with('.') || entry.name.starts_with('@') {
                continue;
            }
            if entry.folder {
                waiting.push(format!("{}/", entry.href.trim_end_matches('/')));
            } else if entry.href.starts_with(&root) {
                photos.extend(photo(&entry.href, &entry.name, entry.modified));
            }
        }
    }
    Ok(photos)
}

/// Puts the file at `path` into the folder `folder_url` of a WebDAV server;
/// false when it is there already
pub(super) async fn put_webdav(account: &Account, folder_url: &str, path: &Path) -> Result<bool, String> {
    let (name, size, modified) = file_facts(path)?;
    // Made once; it is there already the next time
    let answer = request(account, "MKCOL", folder_url, None).await?;
    if answer.status >= 300 && answer.status != 405 {
        return Err(failed(&answer));
    }
    // A file of the same name is the same photo when it is as large;
    // another one gets a number
    for number in 1..100 {
        let url = format!("{folder_url}/{}", glib::Uri::escape_string(&numbered(&name, number), None, false));
        let mut headers = login(account).await?.headers;
        headers.push(("Depth".into(), "0".into()));
        let answer = send("PROPFIND", &url, &headers, None).await?;
        if answer.status < 300 {
            let there = element(&answer.text(), "getcontentlength").and_then(|length| length.trim().parse::<u64>().ok());
            if there == Some(size) {
                return Ok(false);
            }
            continue;
        }
        if answer.status != 404 {
            return Err(failed(&answer));
        }
        // Never over a file that came meanwhile
        let headers = [("X-OC-MTime".to_string(), modified.to_string()), ("If-None-Match".to_string(), "*".to_string())];
        let answer = request_file(account, "PUT", &url, &headers, &content_type(path), path).await?;
        if answer.status == 412 {
            continue;
        }
        if answer.status >= 300 {
            return Err(failed(&answer));
        }
        return Ok(true);
    }
    Err("Too many files of this name".to_string())
}

/// `name`, from the second on with its `number`
pub(super) fn numbered(name: &str, number: u32) -> String {
    match name.rsplit_once('.') {
        _ if number == 1 => name.to_string(),
        Some((stem, extension)) if !stem.is_empty() => format!("{stem} ({number}).{extension}"),
        _ => format!("{name} ({number})"),
    }
}

// S3

thread_local! {
    /// The region of each account's bucket, once the server named it
    static REGIONS: RefCell<HashMap<String, String>> = RefCell::default();
}

fn sha256(data: &[u8]) -> String {
    glib::compute_checksum_for_data(glib::ChecksumType::Sha256, data).map(|sum| sum.to_string()).unwrap_or_default()
}

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let hex = glib::compute_hmac_for_data(glib::ChecksumType::Sha256, key, data.as_bytes());
    (0..hex.len() / 2).filter_map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()).collect()
}

/// Escaped as S3 wants it for signing: everything but letters, digits and
/// "-._~", and "/" unless it is `whole`
fn escape(text: &str, whole: bool) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(byte as char),
            b'/' if !whole => out.push('/'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// The headers that sign a request to S3, version 4
fn sign(
    account: &Account,
    secret: &str,
    method: &str,
    path: &str,
    query: &str,
    payload: &str,
    region: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<(String, String)> {
    let host = origin(&account.url).split_once("://").map(|(_, host)| host.to_string()).unwrap_or_default();
    let (stamp, day) = (now.format("%Y%m%dT%H%M%SZ").to_string(), now.format("%Y%m%d").to_string());
    let signed = "host;x-amz-content-sha256;x-amz-date";
    let canonical = format!(
        "{method}\n{path}\n{query}\nhost:{host}\nx-amz-content-sha256:{payload}\nx-amz-date:{stamp}\n\n{signed}\n{payload}"
    );
    let scope = format!("{day}/{region}/s3/aws4_request");
    let text = format!("AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}", sha256(canonical.as_bytes()));
    let key = [region, "s3", "aws4_request"]
        .iter()
        .fold(hmac(format!("AWS4{secret}").as_bytes(), &day), |key, part| hmac(&key, part));
    let signature: String = hmac(&key, &text).iter().map(|byte| format!("{byte:02x}")).collect();
    vec![
        ("x-amz-date".into(), stamp),
        ("x-amz-content-sha256".into(), payload.to_string()),
        (
            "Authorization".into(),
            format!(
                "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={signature}",
                account.user
            ),
        ),
    ]
}

/// The headers and address for a request about `key` in the account's bucket
pub(super) async fn s3_request(
    account: &Account,
    method: &str,
    key: &str,
    query: &[(&str, &str)],
    payload: &str,
) -> Result<(String, Vec<(String, String)>), String> {
    // The secret key, kept with the sign-in
    let secret = login(account).await?.download;
    let bucket = url_path(&account.url);
    let path = if key.is_empty() { bucket.trim_end_matches('/').to_string() } else { format!("{bucket}{}", escape(key, false)) };
    let mut query: Vec<String> = query.iter().map(|(name, value)| format!("{}={}", escape(name, true), escape(value, true))).collect();
    query.sort();
    let query = query.join("&");
    let region = REGIONS
        .with_borrow(|regions| regions.get(&account.id).cloned())
        .unwrap_or_else(|| "us-east-1".to_string());
    let headers = sign(account, &secret, method, &path, &query, payload, &region, chrono::DateTime::from_timestamp(glib::real_time() / 1_000_000, 0).unwrap_or_default());
    let question = if query.is_empty() { "" } else { "?" };
    Ok((format!("{}{path}{question}{query}", origin(&account.url)), headers))
}

/// Whether the server told the bucket is in another region, which is kept
fn learned_region(account: &Account, answer: &Answer) -> bool {
    if !matches!(answer.status, 400 | 403 | 301) {
        return false;
    }
    let text = answer.text();
    let Some(region) = element(&text, "Region").filter(|region| !region.is_empty()) else {
        return false;
    };
    REGIONS.with_borrow_mut(|regions| regions.insert(account.id.clone(), region.to_string())).as_deref() != Some(region)
}

/// One object of a bucket
pub(super) struct Object {
    pub key: String,
    pub size: u64,
    /// The MD5 of the content, for files not sent in parts
    pub etag: String,
    pub modified: i64,
}

impl Object {
    /// Whether it is in the folder for uploads as `name`, or numbered as
    /// another of that name
    pub fn is_called(&self, name: &str) -> bool {
        self.key.strip_prefix(&format!("{UPLOAD_FOLDER}/")).is_some_and(|key| {
            (1..100).any(|number| numbered(name, number) == key)
        })
    }
}

/// The objects in the account's bucket whose key begins with `prefix`; only
/// the first page when `check`
pub(super) async fn s3_objects(account: &Account, prefix: &str, check: bool) -> Result<Vec<Object>, String> {
    let empty = sha256(b"");
    let mut objects = Vec::new();
    let mut next: Option<String> = None;
    loop {
        let mut query = vec![("list-type", "2"), ("prefix", prefix)];
        if let Some(token) = &next {
            query.push(("continuation-token", token));
        }
        let mut answer;
        let mut attempt = 0;
        loop {
            let (url, headers) = s3_request(account, "GET", "", &query, &empty).await?;
            answer = send("GET", &url, &headers, None).await?;
            attempt += 1;
            if attempt > 1 || !learned_region(account, &answer) {
                break;
            }
        }
        if answer.status >= 300 {
            return Err(failed(&answer));
        }
        let text = answer.text();
        if !text.contains("ListBucketResult") {
            return Err("This address is not an S3 bucket".into());
        }
        for part in text.split("<Contents>").skip(1) {
            let Some(key) = element(part, "Key").map(unescape) else { continue };
            objects.push(Object {
                key,
                size: element(part, "Size").and_then(|size| size.parse().ok()).unwrap_or(0),
                etag: element(part, "ETag").map(unescape).unwrap_or_default().trim_matches('"').to_string(),
                modified: element(part, "LastModified").and_then(iso_seconds).unwrap_or_default(),
            });
        }
        next = element(&text, "NextContinuationToken").map(unescape);
        if next.is_none() || check || element(&text, "IsTruncated") != Some("true") {
            return Ok(objects);
        }
    }
}

pub(super) async fn list_s3(account: &Account) -> Result<Vec<Photo>, String> {
    Ok(s3_objects(account, "", false)
        .await?
        .iter()
        .filter(|object| !object.key.split('/').any(|part| part.starts_with('.')))
        .filter_map(|object| photo(&object.key, object.key.rsplit('/').next()?, object.modified))
        .collect())
}

pub(super) async fn upload_s3(account: &Account, path: &Path) -> Result<bool, String> {
    let (name, size, _) = file_facts(path)?;
    if size > 5 << 30 {
        return Err("Files over 5 GB cannot be sent to S3".into());
    }
    let owned = path.to_owned();
    let (md5, sum) = gio::spawn_blocking(move || {
        Ok::<_, String>((
            checksum_file(&owned, glib::ChecksumType::Md5)?,
            checksum_file(&owned, glib::ChecksumType::Sha256)?,
        ))
    })
    .await
    .unwrap_or_else(|_| Err("Could not read the file".into()))?;
    let stem = name.rsplit_once('.').map_or(name.as_str(), |(stem, _)| stem);
    let there = s3_objects(account, &format!("{UPLOAD_FOLDER}/{stem}"), false).await?;
    // The same content, or, as not every server's tag is the MD5, the same
    // name and size
    if there.iter().any(|object| object.size == size && (object.etag == md5 || object.is_called(&name))) {
        return Ok(false);
    }
    let key = (1..100)
        .map(|number| format!("{UPLOAD_FOLDER}/{}", numbered(&name, number)))
        .find(|key| there.iter().all(|object| object.key != *key))
        .ok_or("Too many files of this name")?;
    let (url, headers) = s3_request(account, "PUT", &key, &[], &sum).await?;
    let answer = send_file("PUT", &url, &headers, &content_type(path), path).await?;
    if answer.status >= 300 { Err(failed(&answer)) } else { Ok(true) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_from_names() {
        let at = |text: &str| Some(chrono::NaiveDateTime::parse_from_str(text, "%F %T").unwrap().and_utc().timestamp());
        assert_eq!(date_in_name("IMG_20240131_142530.jpg"), at("2024-01-31 14:25:30"));
        assert_eq!(date_in_name("PXL_20240131_142530123.jpg"), at("2024-01-31 14:25:30"));
        assert_eq!(date_in_name("Screenshot 2024-01-31.png"), at("2024-01-31 00:00:00"));
        assert_eq!(date_in_name("DSC_0012.jpg"), None);
        assert_eq!(date_in_name("99120240131.jpg"), None);
    }

    /// The example in Amazon's documentation of signature version 4
    #[test]
    fn signs_as_amazon_does() {
        let account = Account {
            id: "x".into(),
            service: Service::S3,
            url: "https://examplebucket.s3.amazonaws.com".into(),
            user: "AKIAIOSFODNN7EXAMPLE".into(),
        };
        let now = chrono::DateTime::parse_from_rfc3339("2013-05-24T00:00:00Z").unwrap().to_utc();
        let headers = sign(
            &account,
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            "GET",
            "/",
            "max-keys=2&prefix=J",
            &sha256(b""),
            "us-east-1",
            now,
        );
        assert!(headers[2].1.ends_with("34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7"), "{headers:?}");
    }

    #[test]
    fn numbers_names() {
        assert_eq!(numbered("a.b.jpg", 1), "a.b.jpg");
        assert_eq!(numbered("a.b.jpg", 2), "a.b (2).jpg");
        assert_eq!(numbered(".x", 2), ".x (2)");
    }
}
