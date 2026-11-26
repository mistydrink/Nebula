//! One background thread owns the Spotify client so the UI never blocks on the network.
//! The UI sends `Cmd`s; the worker answers with `Evt`s and wakes the UI with `request_repaint`.

use crate::spotify::{ApiError, Device, PlayTarget, Playback, Spotify};
use eframe::egui;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

pub enum Cmd {
    SetClientId(String),
    Login,
    Logout,
    Play(PlayTarget, Option<String>),
    Toggle(bool),
    Next,
    Prev,
    Seek(u64),
    Volume(u8),
    Shuffle(bool),
    Repeat(String),
    Devices,
    Transfer(String),
    /// Window focus changed: poll faster when the user is looking.
    Focused(bool),
}

pub enum Evt {
    SignedIn(bool),
    LoggingIn,
    State(Option<Playback>),
    Art(String, egui::ColorImage),
    Devices(Vec<Device>),
    Error(String),
    NoDevice,
}

pub struct Worker {
    pub tx: Sender<Cmd>,
    pub rx: Receiver<Evt>,
}

pub fn spawn(ctx: egui::Context, client_id: String) -> Worker {
    let (tx, cmd_rx) = channel::<Cmd>();
    let (evt_tx, rx) = channel::<Evt>();
    std::thread::Builder::new()
        .name("spotify".into())
        .spawn(move || run(ctx, client_id, cmd_rx, evt_tx))
        .expect("spawn worker");
    Worker { tx, rx }
}

fn run(ctx: egui::Context, mut client_id: String, rx: Receiver<Cmd>, tx: Sender<Evt>) {
    let send = |e: Evt| {
        let _ = tx.send(e);
        ctx.request_repaint();
    };
    let mut sp = Spotify::new(&client_id, crate::spotify::saved_refresh_token());
    let mut focused = true;
    let mut last_art: Option<String> = None;
    let mut backoff_until = Instant::now();
    let mut next_poll = Instant::now();
    send(Evt::SignedIn(sp.has_session() && !client_id.is_empty()));

    let report = |e: ApiError, sp: &Spotify, backoff: &mut Instant| match e {
        ApiError::NoDevice => send(Evt::NoDevice),
        ApiError::Auth(_) => {
            send(Evt::Error(e.to_string()));
            send(Evt::SignedIn(sp.has_session()));
        }
        ApiError::RateLimited(s) => {
            *backoff = Instant::now() + Duration::from_secs(s);
            send(Evt::Error(e.to_string()));
        }
        _ => send(Evt::Error(e.to_string())),
    };

    loop {
        let wait = next_poll.saturating_duration_since(Instant::now());
        let cmd = match rx.recv_timeout(wait) {
            Ok(c) => Some(c),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return, // window closed
        };

        let mut poll_soon = false;
        if let Some(cmd) = cmd {
            let res: Result<(), ApiError> = match cmd {
                Cmd::SetClientId(id) => {
                    sp = Spotify::new(&id, None);
                    client_id = id;
                    Ok(())
                }
                Cmd::Login => {
                    send(Evt::LoggingIn);
                    let r = sp.login();
                    send(Evt::SignedIn(sp.has_session()));
                    poll_soon = r.is_ok();
                    r
                }
                Cmd::Logout => {
                    crate::spotify::forget_refresh_token();
                    sp = Spotify::new(&client_id, None);
                    send(Evt::State(None));
                    send(Evt::SignedIn(false));
                    Ok(())
                }
                Cmd::Focused(f) => {
                    focused = f;
                    poll_soon = f;
                    Ok(())
                }
                _ if !sp.has_session() => Ok(()),
                Cmd::Play(t, dev) => {
                    poll_soon = true;
                    // If nothing is active, wake this computer's Spotify app first.
                    match sp.play_target(&t, dev.as_deref()) {
                        Err(ApiError::NoDevice) => match pick_device(&mut sp) {
                            Some(id) => sp.play_target(&t, Some(&id)),
                            None => Err(ApiError::NoDevice),
                        },
                        r => r,
                    }
                }
                Cmd::Toggle(play) => {
                    poll_soon = true;
                    if play {
                        sp.resume()
                    } else {
                        sp.pause()
                    }
                }
                Cmd::Next => {
                    poll_soon = true;
                    sp.next()
                }
                Cmd::Prev => {
                    poll_soon = true;
                    sp.previous()
                }
                Cmd::Seek(ms) => {
                    poll_soon = true;
                    sp.seek(ms)
                }
                Cmd::Volume(v) => sp.volume(v),
                Cmd::Shuffle(on) => {
                    poll_soon = true;
                    sp.shuffle(on)
                }
                Cmd::Repeat(m) => {
                    poll_soon = true;
                    sp.repeat(&m)
                }
                Cmd::Devices => sp.devices().map(|d| send(Evt::Devices(d))),
                Cmd::Transfer(id) => {
                    poll_soon = true;
                    sp.transfer(&id, true)
                }
            };
            if let Err(e) = res {
                report(e, &sp, &mut backoff_until);
            }
            if poll_soon {
                // Spotify needs a moment before the new state shows up.
                next_poll = Instant::now() + Duration::from_millis(350);
            }
            continue;
        }

        // ---- poll ----
        if !sp.has_session() || Instant::now() < backoff_until {
            next_poll = Instant::now() + Duration::from_secs(2);
            continue;
        }
        match sp.playback() {
            Ok(state) => {
                let url = state
                    .as_ref()
                    .and_then(|s| s.track.as_ref())
                    .and_then(|t| t.art_url.clone());
                let playing = state.as_ref().map(|s| s.is_playing).unwrap_or(false);
                send(Evt::State(state));
                if url != last_art {
                    last_art = url.clone();
                    if let Some(u) = url {
                        if let Some(img) = sp.fetch_bytes(&u).ok().and_then(|b| decode(&b)) {
                            send(Evt::Art(u, img));
                        }
                    }
                }
                // Polling cadence: quick while visible and playing, lazy otherwise.
                next_poll = Instant::now()
                    + Duration::from_millis(match (focused, playing) {
                        (true, true) => 1500,
                        (true, false) => 3000,
                        (false, true) => 4000,
                        (false, false) => 10000,
                    });
            }
            Err(e) => {
                next_poll = Instant::now() + Duration::from_secs(5);
                report(e, &sp, &mut backoff_until);
            }
        }
    }
}

/// Prefer this computer's Spotify app, then any device Spotify lists.
fn pick_device(sp: &mut Spotify) -> Option<String> {
    let devices = sp.devices().ok()?;
    let me = hostname_hint();
    devices
        .iter()
        .find(|d| {
            d.kind == "Computer"
                && me
                    .as_ref()
                    .is_some_and(|h| d.name.to_lowercase().contains(h))
        })
        .or_else(|| devices.iter().find(|d| d.kind == "Computer"))
        .or_else(|| devices.first())
        .and_then(|d| d.id.clone())
}

fn hostname_hint() -> Option<String> {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .map(|h| h.to_lowercase())
}

fn decode(bytes: &[u8]) -> Option<egui::ColorImage> {
    let img = image::load_from_memory(bytes).ok()?;
    // Art is drawn at ~220pt; 300px keeps it crisp on retina without wasting memory.
    let img = if img.width() > 320 {
        img.thumbnail(320, 320)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    ))
}
