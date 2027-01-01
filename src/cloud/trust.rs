// Copyright (c) 2026 Blick contributors
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Servers with a certificate of their own: the user looks at its
//! fingerprint once, and from then on only that very certificate is taken
//! for that server. And signing in through the browser, which works with
//! whatever single sign-on the server uses.

use super::*;

/// A certificate the system does not trust
#[derive(Debug, Clone)]
pub struct Untrusted {
    /// Host and port
    pub server: String,
    /// SHA-256, in pairs of digits
    pub fingerprint: String,
    pem: String,
}

thread_local! {
    static REFUSED: RefCell<Option<Untrusted>> = const { RefCell::new(None) };
    static TRUSTED: RefCell<Option<HashMap<String, String>>> = const { RefCell::new(None) };
}

fn trusted_path() -> PathBuf {
    glib::user_config_dir().join("blick").join("trusted-certificates.tsv")
}

fn trusted(server: &str) -> Option<String> {
    TRUSTED.with_borrow_mut(|trusted| {
        trusted
            .get_or_insert_with(|| {
                std::fs::read_to_string(trusted_path())
                    .unwrap_or_default()
                    .lines()
                    .filter_map(|line| line.split_once('\t'))
                    .map(|(server, fingerprint)| (server.to_string(), fingerprint.to_string()))
                    .collect()
            })
            .get(server)
            .cloned()
    })
}

fn server_of(url: &str) -> String {
    glib::Uri::parse(url, glib::UriFlags::NONE).map_or_else(
        |_| url.to_string(),
        |uri| format!("{}:{}", uri.host().unwrap_or_default(), if uri.port() > 0 { uri.port() } else { 443 }),
    )
}

fn fingerprint(pem: &str) -> Option<String> {
    let body: String = pem.lines().skip_while(|line| !line.contains("BEGIN CERTIFICATE")).skip(1).take_while(|line| !line.starts_with("-----")).collect();
    let sum = glib::compute_checksum_for_data(glib::ChecksumType::Sha256, &glib::base64_decode(&body))?;
    let pairs: Vec<&str> = sum.as_bytes().chunks(2).filter_map(|pair| std::str::from_utf8(pair).ok()).collect();
    Some(pairs.join(":").to_uppercase())
}

/// A request that takes the certificates the user trusts
pub(super) fn message(method: &str, url: &str) -> Result<soup::Message, String> {
    let message = soup::Message::new(method, url).map_err(|_| format!("Not a valid address: {url}"))?;
    message.connect_accept_certificate(|message, certificate, _| {
        let Some(url) = message.uri().map(|uri| uri.to_str().to_string()) else {
            return false;
        };
        let server = server_of(&url);
        let Some(pem) = certificate.certificate_pem().map(|pem| pem.to_string()) else {
            return false;
        };
        let Some(fingerprint) = fingerprint(&pem) else {
            return false;
        };
        if trusted(&server).as_deref() == Some(fingerprint.as_str()) {
            return true;
        }
        REFUSED.set(Some(Untrusted { server, fingerprint, pem }));
        false
    });
    Ok(message)
}

/// The certificate the last request failed for, if that was why
pub fn take_refused() -> Option<Untrusted> {
    REFUSED.take()
}

/// Takes `certificate` for its server from now on
pub fn trust(certificate: &Untrusted) -> Result<(), String> {
    // Reads the file first, so it is not written over
    let _ = trusted(&certificate.server);
    let text = TRUSTED.with_borrow_mut(|trusted| {
        let trusted = trusted.get_or_insert_default();
        trusted.insert(certificate.server.clone(), certificate.fingerprint.clone());
        trusted.iter().map(|(server, fingerprint)| format!("{server}\t{fingerprint}\n")).collect::<String>()
    });
    let path = trusted_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(path, text).map_err(|err| err.to_string())?;
    // For the video player, which connects on its own
    std::fs::write(pem_path(&certificate.server), &certificate.pem).map_err(|err| err.to_string())
}

fn pem_path(server: &str) -> PathBuf {
    glib::user_config_dir().join("blick").join(format!("{}.pem", server.replace([':', '/'], "_")))
}

/// The certificate trusted for the server of `url`, for the video player
pub fn certificate_file(url: &str) -> Option<PathBuf> {
    Some(pem_path(&server_of(url))).filter(|path| path.is_file())
}

// Nextcloud in the browser

/// A sign-in waiting to be allowed in the browser
pub struct BrowserLogin {
    /// The page to open
    pub page: String,
    token: String,
    endpoint: String,
    url: String,
}

/// Asks the Nextcloud server at `url` for a page to sign in on
pub async fn nextcloud_browser(url: &str) -> Result<BrowserLogin, String> {
    let url = Account::new(Service::Nextcloud, url, "").url;
    let answer = send("POST", &format!("{url}/index.php/login/v2"), &[], None).await?;
    if answer.status >= 300 {
        return Err(failed(&answer));
    }
    let json = answer.json()?;
    let text = |value: &serde_json::Value| value.as_str().map(str::to_string).ok_or("Unexpected answer");
    let login = BrowserLogin {
        page: text(&json["login"])?,
        token: text(&json["poll"]["token"])?,
        endpoint: text(&json["poll"]["endpoint"])?,
        url,
    };
    // The browser is only sent to web pages
    if !login.page.starts_with("https://") && !login.page.starts_with("http://") {
        return Err("Unexpected answer".into());
    }
    Ok(login)
}

/// Waits for the sign-in in the browser, and adds the account with the app
/// password Nextcloud makes for it
pub async fn nextcloud_browser_finish(login: BrowserLogin) -> Result<(), String> {
    let body = format!("token={}", glib::Uri::escape_string(&login.token, None, false));
    for _ in 0..200 {
        glib::timeout_future_seconds(3).await;
        let form = Some(("application/x-www-form-urlencoded", body.as_bytes()));
        let answer = send("POST", &login.endpoint, &[], form).await?;
        if answer.status == 404 {
            continue;
        }
        if answer.status >= 300 {
            return Err(failed(&answer));
        }
        let json = answer.json()?;
        let (Some(user), Some(password)) = (json["loginName"].as_str(), json["appPassword"].as_str()) else {
            return Err("Unexpected answer".into());
        };
        return add(Service::Nextcloud, &login.url, user, password).await.map(|_| ());
    }
    Err("Nobody signed in in the browser".into())
}
