//! Spotify Web API client: PKCE login on a loopback redirect, token refresh,
//! and the handful of player endpoints Nebula needs.
//!
//! Nebula never streams audio itself. It remote-controls an official Spotify
//! player (the desktop app, phone, speaker…) through Spotify Connect, which is
//! what Spotify's Developer Policy allows. Playback control requires Premium.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

pub const REDIRECT_PORT: u16 = 8898;
pub const REDIRECT_URI: &str = "http://127.0.0.1:8898/callback";
const SCOPES: &str =
    "user-read-playback-state user-modify-playback-state user-read-currently-playing";
const API: &str = "https://api.spotify.com/v1";
const ACCOUNTS: &str = "https://accounts.spotify.com";
const KEYRING_SERVICE: &str = "nebula-player";
const KEYRING_USER: &str = "spotify-refresh-token";

// ---------- data the UI needs ----------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub id: String,
    pub name: String,
    pub artists: String,
    pub album: String,
    pub art_url: Option<String>,
    pub duration_ms: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Playback {
    pub is_playing: bool,
    pub progress_ms: u64,
    pub shuffle: bool,
    pub repeat: String, // "off" | "context" | "track"
    pub volume: Option<u8>,
    pub device: Option<Device>,
    pub track: Option<Track>,
    /// When this state was fetched, so the UI can move the progress bar between polls.
    pub fetched: Option<Instant>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Device {
    pub id: Option<String>,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub is_active: bool,
    pub volume_percent: Option<u8>,
    #[serde(default)]
    pub supports_volume: bool,
}

// ---------- raw API shapes ----------

#[derive(Deserialize)]
struct RawPlayback {
    is_playing: bool,
    progress_ms: Option<u64>,
    #[serde(default)]
    shuffle_state: bool,
    #[serde(default = "off")]
    repeat_state: String,
    device: Option<Device>,
    item: Option<RawItem>,
}
fn off() -> String {
    "off".into()
}
#[derive(Deserialize)]
struct RawItem {
    #[serde(default)]
    id: Option<String>,
    name: String,
    #[serde(default)]
    duration_ms: u64,
    #[serde(default)]
    artists: Vec<RawNamed>,
    album: Option<RawAlbum>,
    // podcast episodes carry `show` + `images` instead of artists/album
    show: Option<RawNamed>,
    #[serde(default)]
    images: Vec<RawImage>,
}
#[derive(Deserialize)]
struct RawNamed {
    name: String,
}
#[derive(Deserialize)]
struct RawAlbum {
    name: String,
    #[serde(default)]
    images: Vec<RawImage>,
}
#[derive(Deserialize)]
struct RawImage {
    url: String,
    width: Option<u32>,
}
#[derive(Deserialize)]
struct RawDevices {
    devices: Vec<Device>,
}
#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: u64,
    refresh_token: Option<String>,
}

/// Pick the smallest image that is still at least 300px wide (album art is shown at ~220px).
fn pick_image(images: &[RawImage]) -> Option<String> {
    let mut v: Vec<&RawImage> = images.iter().collect();
    v.sort_by_key(|i| i.width.unwrap_or(0));
    v.iter()
        .find(|i| i.width.unwrap_or(0) >= 300)
        .or(v.last())
        .map(|i| i.url.clone())
}

impl From<RawPlayback> for Playback {
    fn from(r: RawPlayback) -> Self {
        let track = r.item.map(|it| {
            let (artists, album, art) = match (&it.album, &it.show) {
                (Some(al), _) => (
                    it.artists
                        .iter()
                        .map(|a| a.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    al.name.clone(),
                    pick_image(&al.images),
                ),
                (None, Some(show)) => (show.name.clone(), String::new(), pick_image(&it.images)),
                _ => (String::new(), String::new(), None),
            };
            Track {
                id: it.id.unwrap_or_default(),
                name: it.name,
                artists,
                album,
                art_url: art,
                duration_ms: it.duration_ms,
            }
        });
        Playback {
            is_playing: r.is_playing,
            progress_ms: r.progress_ms.unwrap_or(0),
            shuffle: r.shuffle_state,
            repeat: r.repeat_state,
            volume: r.device.as_ref().and_then(|d| d.volume_percent),
            device: r.device,
            track,
            fetched: Some(Instant::now()),
        }
    }
}

// ---------- link parsing ----------

/// What to play, parsed from a pasted link or URI.
#[derive(Clone, Debug, PartialEq)]
pub enum PlayTarget {
    /// playlist, album, artist or show: played as a context
    Context(String),
    /// a single track or episode
    Item(String),
}

/// Accepts `https://open.spotify.com/playlist/<id>?si=…`, `…/intl-xx/album/<id>`,
/// `spotify:playlist:<id>` or a bare 22-character playlist id.
pub fn parse_link(input: &str) -> Option<PlayTarget> {
    let s = input.trim();
    let (kind, id) = if let Some(rest) = s.strip_prefix("spotify:") {
        let mut it = rest.split(':');
        (it.next()?.to_string(), it.next()?.to_string())
    } else if s.contains("open.spotify.com/") {
        let path = s.split("open.spotify.com/").nth(1)?;
        let path = path.split(['?', '#']).next()?;
        let parts: Vec<&str> = path
            .split('/')
            .filter(|p| !p.is_empty() && !p.starts_with("intl-"))
            .collect();
        let i = parts.iter().position(|p| {
            matches!(
                *p,
                "playlist" | "album" | "artist" | "show" | "track" | "episode"
            )
        })?;
        (parts[i].to_string(), parts.get(i + 1)?.to_string())
    } else if s.len() == 22 && s.chars().all(|c| c.is_ascii_alphanumeric()) {
        ("playlist".to_string(), s.to_string())
    } else {
        return None;
    };
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    let uri = format!("spotify:{kind}:{id}");
    match kind.as_str() {
        "playlist" | "album" | "artist" | "show" => Some(PlayTarget::Context(uri)),
        "track" | "episode" => Some(PlayTarget::Item(uri)),
        _ => None,
    }
}

// ---------- helpers ----------

fn pct(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn random_b64(n: usize) -> String {
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).expect("system randomness unavailable");
    URL_SAFE_NO_PAD.encode(buf)
}

pub fn saved_refresh_token() -> Option<String> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
        .ok()?
        .get_password()
        .ok()
}
fn save_refresh_token(t: &str) {
    if let Ok(e) = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER) {
        let _ = e.set_password(t);
    }
}
pub fn forget_refresh_token() {
    if let Ok(e) = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER) {
        let _ = e.delete_credential();
    }
}

#[derive(Debug)]
pub enum ApiError {
    /// Not logged in or refresh token revoked.
    Auth(String),
    /// No Spotify app is open/active to control.
    NoDevice,
    /// Account isn't Premium, or the user isn't on the app's allowlist.
    Forbidden(String),
    RateLimited(u64),
    Other(String),
}
impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Auth(m) => write!(f, "Sign-in problem: {m}"),
            ApiError::NoDevice => write!(
                f,
                "Open Spotify on this computer (or any device), then try again."
            ),
            ApiError::Forbidden(m) => write!(f, "Spotify refused: {m}"),
            ApiError::RateLimited(s) => write!(f, "Spotify asked us to slow down for {s}s."),
            ApiError::Other(m) => write!(f, "{m}"),
        }
    }
}

// ---------- client ----------

pub struct Spotify {
    agent: ureq::Agent,
    client_id: String,
    access: Option<String>,
    refresh: Option<String>,
    expires: Instant,
}

impl Spotify {
    pub fn new(client_id: &str, refresh: Option<String>) -> Self {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(10)))
            .user_agent("Nebula/0.1")
            .build();
        Spotify {
            agent: ureq::Agent::new_with_config(config),
            client_id: client_id.trim().to_string(),
            access: None,
            refresh,
            expires: Instant::now(),
        }
    }

    pub fn has_session(&self) -> bool {
        self.refresh.is_some() || self.access.is_some()
    }

    /// Full browser login. Blocks until the user finishes (or 3 minutes pass).
    pub fn login(&mut self) -> Result<(), ApiError> {
        if self.client_id.len() < 16 {
            return Err(ApiError::Auth("that Client ID doesn't look right".into()));
        }
        let listener = TcpListener::bind(("127.0.0.1", REDIRECT_PORT)).map_err(|e| {
            ApiError::Auth(format!(
                "couldn't open port {REDIRECT_PORT} for the login callback ({e})"
            ))
        })?;
        listener.set_nonblocking(true).ok();

        let verifier = random_b64(64);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let state = random_b64(16);
        let url = format!(
            "{ACCOUNTS}/authorize?client_id={}&response_type=code&redirect_uri={}&code_challenge_method=S256&code_challenge={}&scope={}&state={}",
            pct(&self.client_id), pct(REDIRECT_URI), challenge, pct(SCOPES), state
        );
        open::that_detached(&url)
            .map_err(|e| ApiError::Auth(format!("couldn't open your browser ({e})")))?;

        let deadline = Instant::now() + Duration::from_secs(180);
        let code = loop {
            if Instant::now() > deadline {
                return Err(ApiError::Auth("login timed out".into()));
            }
            let (mut stream, _) = match listener.accept() {
                Ok(s) => s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(120));
                    continue;
                }
                Err(e) => return Err(ApiError::Auth(e.to_string())),
            };
            stream.set_nonblocking(false).ok();
            stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
            let mut line = String::new();
            let _ = BufReader::new(&stream).read_line(&mut line);
            // "GET /callback?code=…&state=… HTTP/1.1"
            let target = line.split_whitespace().nth(1).unwrap_or("");
            if !target.starts_with("/callback") {
                let _ = stream.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                continue;
            }
            let query = target.split('?').nth(1).unwrap_or("");
            let mut code = None;
            let mut got_state = None;
            let mut error = None;
            for pair in query.split('&') {
                let mut kv = pair.splitn(2, '=');
                match (kv.next(), kv.next()) {
                    (Some("code"), Some(v)) => code = Some(v.to_string()),
                    (Some("state"), Some(v)) => got_state = Some(v.to_string()),
                    (Some("error"), Some(v)) => error = Some(v.to_string()),
                    _ => {}
                }
            }
            let ok =
                error.is_none() && code.is_some() && got_state.as_deref() == Some(state.as_str());
            let body = callback_page(ok);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            if let Some(e) = error {
                return Err(ApiError::Auth(if e == "access_denied" {
                    "you cancelled the login".into()
                } else {
                    e
                }));
            }
            if !ok {
                return Err(ApiError::Auth(
                    "the login response didn't match (state check failed)".into(),
                ));
            }
            break code.unwrap();
        };

        let tok = self.token_request(&[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", REDIRECT_URI),
            ("client_id", &self.client_id.clone()),
            ("code_verifier", &verifier),
        ])?;
        self.apply_token(tok);
        Ok(())
    }

    fn token_request(&self, form: &[(&str, &str)]) -> Result<TokenResponse, ApiError> {
        let mut res = self
            .agent
            .post(format!("{ACCOUNTS}/api/token"))
            .send_form(form.iter().copied())
            .map_err(|e| ApiError::Other(format!("network error: {e}")))?;
        let status = res.status().as_u16();
        if status != 200 {
            let body = res.body_mut().read_to_string().unwrap_or_default();
            return Err(ApiError::Auth(format!(
                "token request failed ({status}) {}",
                short(&body)
            )));
        }
        res.body_mut()
            .read_json::<TokenResponse>()
            .map_err(|e| ApiError::Other(e.to_string()))
    }

    fn apply_token(&mut self, t: TokenResponse) {
        self.access = Some(t.access_token);
        self.expires = Instant::now() + Duration::from_secs(t.expires_in.saturating_sub(60));
        if let Some(r) = t.refresh_token {
            save_refresh_token(&r);
            self.refresh = Some(r);
        }
    }

    fn refresh(&mut self) -> Result<(), ApiError> {
        let r = self
            .refresh
            .clone()
            .ok_or_else(|| ApiError::Auth("not signed in".into()))?;
        match self.token_request(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", &r),
            ("client_id", &self.client_id.clone()),
        ]) {
            Ok(t) => {
                self.apply_token(t);
                Ok(())
            }
            Err(e) => {
                // a revoked/expired refresh token: start over
                self.refresh = None;
                self.access = None;
                forget_refresh_token();
                Err(e)
            }
        }
    }

    fn token(&mut self) -> Result<String, ApiError> {
        if self.access.is_none() || Instant::now() >= self.expires {
            self.refresh()?;
        }
        Ok(self.access.clone().unwrap())
    }

    /// One API call with a single retry after refreshing on 401.
    /// Returns `Ok(None)` for 204 No Content.
    fn call(
        &mut self,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<Option<String>, ApiError> {
        for attempt in 0..2 {
            let auth = format!("Bearer {}", self.token()?);
            let url = format!("{API}{path}");
            let res = match method {
                "GET" => self.agent.get(&url).header("Authorization", &auth).call(),
                "POST" => {
                    let r = self.agent.post(&url).header("Authorization", &auth);
                    match &body {
                        Some(b) => r.send_json(b),
                        None => r.header("Content-Length", "0").send_empty(),
                    }
                }
                _ => {
                    let r = self.agent.put(&url).header("Authorization", &auth);
                    match &body {
                        Some(b) => r.send_json(b),
                        None => r.header("Content-Length", "0").send_empty(),
                    }
                }
            };
            let mut res = res.map_err(|e| ApiError::Other(format!("network error: {e}")))?;
            let status = res.status().as_u16();
            let retry_after = res
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(5);
            let text = res.body_mut().read_to_string().unwrap_or_default();
            match status {
                200 | 201 | 203 => return Ok(Some(text)),
                204 | 202 => return Ok(None),
                401 if attempt == 0 => {
                    self.access = None;
                    continue;
                }
                401 => return Err(ApiError::Auth("Spotify rejected the session".into())),
                404 if text.contains("NO_ACTIVE_DEVICE")
                    || text.contains("active device")
                    || path.starts_with("/me/player") =>
                {
                    return Err(ApiError::NoDevice)
                }
                403 => {
                    let msg = api_message(&text);
                    let hint = if msg.to_lowercase().contains("premium") {
                        "playback control needs Spotify Premium".to_string()
                    } else if msg.to_lowercase().contains("user")
                        || msg.to_lowercase().contains("registered")
                    {
                        "add your Spotify account under User Management in your app's dashboard"
                            .to_string()
                    } else {
                        msg
                    };
                    return Err(ApiError::Forbidden(hint));
                }
                429 => return Err(ApiError::RateLimited(retry_after)),
                _ => {
                    return Err(ApiError::Other(format!(
                        "Spotify error {status}: {}",
                        api_message(&text)
                    )))
                }
            }
        }
        Err(ApiError::Other("request failed".into()))
    }

    // ---------- player ----------

    pub fn playback(&mut self) -> Result<Option<Playback>, ApiError> {
        match self.call("GET", "/me/player?additional_types=episode", None)? {
            Some(t) if !t.trim().is_empty() => serde_json::from_str::<RawPlayback>(&t)
                .map(|r| Some(r.into()))
                .map_err(|e| ApiError::Other(format!("couldn't read player state: {e}"))),
            _ => Ok(None),
        }
    }

    pub fn devices(&mut self) -> Result<Vec<Device>, ApiError> {
        let t = self
            .call("GET", "/me/player/devices", None)?
            .unwrap_or_default();
        Ok(serde_json::from_str::<RawDevices>(&t)
            .map(|d| d.devices)
            .unwrap_or_default())
    }

    fn dev_q(device: Option<&str>, first: bool) -> String {
        match device {
            Some(d) => format!("{}device_id={}", if first { "?" } else { "&" }, pct(d)),
            None => String::new(),
        }
    }

    pub fn play_target(
        &mut self,
        target: &PlayTarget,
        device: Option<&str>,
    ) -> Result<(), ApiError> {
        let body = match target {
            PlayTarget::Context(uri) => serde_json::json!({ "context_uri": uri }),
            PlayTarget::Item(uri) => serde_json::json!({ "uris": [uri] }),
        };
        self.call(
            "PUT",
            &format!("/me/player/play{}", Self::dev_q(device, true)),
            Some(body),
        )
        .map(|_| ())
    }
    pub fn resume(&mut self) -> Result<(), ApiError> {
        self.call("PUT", "/me/player/play", None).map(|_| ())
    }
    pub fn pause(&mut self) -> Result<(), ApiError> {
        self.call("PUT", "/me/player/pause", None).map(|_| ())
    }
    pub fn next(&mut self) -> Result<(), ApiError> {
        self.call("POST", "/me/player/next", None).map(|_| ())
    }
    pub fn previous(&mut self) -> Result<(), ApiError> {
        self.call("POST", "/me/player/previous", None).map(|_| ())
    }
    pub fn seek(&mut self, ms: u64) -> Result<(), ApiError> {
        self.call("PUT", &format!("/me/player/seek?position_ms={ms}"), None)
            .map(|_| ())
    }
    pub fn volume(&mut self, pct_: u8) -> Result<(), ApiError> {
        self.call(
            "PUT",
            &format!("/me/player/volume?volume_percent={}", pct_.min(100)),
            None,
        )
        .map(|_| ())
    }
    pub fn shuffle(&mut self, on: bool) -> Result<(), ApiError> {
        self.call("PUT", &format!("/me/player/shuffle?state={on}"), None)
            .map(|_| ())
    }
    pub fn repeat(&mut self, mode: &str) -> Result<(), ApiError> {
        self.call(
            "PUT",
            &format!("/me/player/repeat?state={}", pct(mode)),
            None,
        )
        .map(|_| ())
    }
    pub fn transfer(&mut self, device_id: &str, play: bool) -> Result<(), ApiError> {
        self.call(
            "PUT",
            "/me/player",
            Some(serde_json::json!({ "device_ids": [device_id], "play": play })),
        )
        .map(|_| ())
    }

    /// Download album art (images are on Spotify's public CDN; no token needed).
    pub fn fetch_bytes(&self, url: &str) -> Result<Vec<u8>, ApiError> {
        if !url.starts_with("https://") {
            return Err(ApiError::Other("refusing non-https image".into()));
        }
        let mut res = self
            .agent
            .get(url)
            .call()
            .map_err(|e| ApiError::Other(e.to_string()))?;
        if res.status().as_u16() != 200 {
            return Err(ApiError::Other("image download failed".into()));
        }
        res.body_mut()
            .with_config()
            .limit(4 * 1024 * 1024)
            .read_to_vec()
            .map_err(|e| ApiError::Other(e.to_string()))
    }
}

fn api_message(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
        .unwrap_or_else(|| short(body))
}
fn short(s: &str) -> String {
    s.chars().take(160).collect()
}

fn callback_page(ok: bool) -> String {
    let (title, msg) = if ok {
        (
            "Connected to Nebula",
            "You can close this tab and go back to Nebula.",
        )
    } else {
        (
            "Login didn't finish",
            "Go back to Nebula and try connecting again.",
        )
    };
    format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'><title>{title}</title>\
<body style=\"margin:0;min-height:100vh;display:grid;place-items:center;background:radial-gradient(circle at 70% 20%,#3b1a6e,#0b0618 70%);color:#f5f3ff;font:16px/1.5 -apple-system,Segoe UI,system-ui,sans-serif\">\
<div style=\"padding:32px 40px;border-radius:20px;background:rgba(255,255,255,.08);border:1px solid rgba(255,255,255,.16);text-align:center\">\
<h1 style=\"margin:0 0 8px;font-size:22px\">{title}</h1><p style=\"margin:0;color:#c4b5fd\">{msg}</p></div>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_links() {
        let p = |s| parse_link(s);
        assert_eq!(
            p("https://open.spotify.com/playlist/114jpRMa8PE0zGp2FvXDQ8?si=1432d769866e4a13"),
            Some(PlayTarget::Context(
                "spotify:playlist:114jpRMa8PE0zGp2FvXDQ8".into()
            ))
        );
        assert_eq!(
            p("https://open.spotify.com/intl-de/album/4aawyAB9vmqN3uQ7FjRGTy"),
            Some(PlayTarget::Context(
                "spotify:album:4aawyAB9vmqN3uQ7FjRGTy".into()
            ))
        );
        assert_eq!(
            p("spotify:track:11dFghVXANMlKmJXsNCbNl"),
            Some(PlayTarget::Item(
                "spotify:track:11dFghVXANMlKmJXsNCbNl".into()
            ))
        );
        assert_eq!(
            p("114jpRMa8PE0zGp2FvXDQ8"),
            Some(PlayTarget::Context(
                "spotify:playlist:114jpRMa8PE0zGp2FvXDQ8".into()
            ))
        );
        assert_eq!(p("https://soundcloud.com/x/sets/y"), None);
        assert_eq!(p("hello"), None);
        assert_eq!(p("spotify:playlist:bad id!"), None);
    }

    #[test]
    fn pkce_challenge_is_rfc7636() {
        // RFC 7636 appendix B test vector
        let v = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            URL_SAFE_NO_PAD.encode(Sha256::digest(v.as_bytes())),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn reads_player_state() {
        let j = r#"{"is_playing":true,"progress_ms":42000,"shuffle_state":true,"repeat_state":"context",
          "device":{"id":"d1","name":"MacBook","type":"Computer","is_active":true,"volume_percent":60,"supports_volume":true},
          "context":{"uri":"spotify:playlist:114jpRMa8PE0zGp2FvXDQ8"},
          "item":{"id":"t1","name":"Song","duration_ms":200000,"artists":[{"name":"A"},{"name":"B"}],
          "album":{"name":"Al","images":[{"url":"https://i.scdn.co/a640","width":640},{"url":"https://i.scdn.co/a300","width":300},{"url":"https://i.scdn.co/a64","width":64}]}}}"#;
        let p: Playback = serde_json::from_str::<RawPlayback>(j).unwrap().into();
        let t = p.track.unwrap();
        assert_eq!(t.artists, "A, B");
        assert_eq!(t.art_url.as_deref(), Some("https://i.scdn.co/a300"));
        assert_eq!(p.volume, Some(60));
        assert!(p.shuffle && p.is_playing);
    }
}
