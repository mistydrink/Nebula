# Nebula

A tiny Spotify player for **macOS and Windows**, written in Rust. It has a purple macOS-style glass window, six themes and a mini player mode.

Nebula is a remote control for Spotify. Paste a playlist link and it plays through your own Spotify app using Spotify Connect, so it stays small: a ~7 MB app with no browser engine inside.

<p align="center"><img src="docs/overview.webp" width="690" alt="Nebula: full player and mini player in several themes"></p>
<p align="center"><img src="docs/player.png" width="300" alt="Nebula player"> <img src="docs/setup.png" width="300" alt="Setup screen"></p>

## Features

- **macOS-style glass window on both systems**, with traffic-light buttons. It uses real blur where the OS supports it: vibrancy on macOS, Mica on Windows 11 and Acrylic on Windows 10.
- **Play any Spotify link:** playlist, album, artist or track. Paste it and press Enter.
- **Controls:** play/pause, next and previous, seek, volume, shuffle and repeat (off, playlist or song).
- **Album art and track info**, updated as the song changes.
- **Device picker:** choose to play on this computer, your phone or a speaker.
- **Six themes:** Nebula, Aurora, Ember, Ocean, Graphite and Lavender (light).
- **Mini player:** the green traffic light shrinks the window to a small bar.
- **Keyboard:** Space plays or pauses; ← and → change songs.
- **Light on resources:** native OpenGL rendering with no web view. It checks Spotify less often when the window isn't focused or nothing is playing.

## What you need

- **Spotify Premium.** Spotify only allows playback control for Premium accounts.
- **The Spotify app open somewhere:** this computer, your phone or a speaker. Nebula tells Spotify what to play; it doesn't stream audio itself.

## Setup (one time, about 2 minutes)

1. Go to the [Spotify Developer Dashboard](https://developer.spotify.com/dashboard) and click **Create app**.
2. Fill in any name and description, then:
   - add this **Redirect URI** exactly: `http://127.0.0.1:8898/callback`
   - tick **Web API**
3. Save, then copy the app's **Client ID**.
4. Open Nebula, paste the Client ID and click **Connect Spotify**. Your browser opens; approve, then come back.

The setup screen walks you through the same steps. If Spotify refuses with a 403 error, open your app in the dashboard, go to **User Management** and add the email of your Spotify account.

> New Spotify developer apps run in "Development Mode", which allows up to 5 Spotify accounts. To share Nebula with friends, add each one under User Management.

## Build

```sh
# needs Rust (https://rustup.rs)
cargo run --release
```

- **Try the interface without Spotify:** `NEBULA_DEMO=1 cargo run`
- **Start in a given theme:** `NEBULA_THEME=0..5`
- **Build in a Client ID:** `NEBULA_CLIENT_ID=<id> cargo build --release`

GitHub Actions builds the macOS (Apple Silicon and Intel) and Windows apps on every push. Download them from the **Actions** tab, or from **Releases** when a version tag like `v0.1.0` is pushed.

> **macOS note:** the build isn't signed, so the first time you open it, right-click the app and choose **Open**.

## Privacy

- **Login:** Nebula logs in to Spotify with PKCE, so there's no client secret. Your login (a refresh token) is stored in the OS keychain: Keychain on macOS, Credential Manager on Windows.
- **Settings:** your Client ID, theme and last link go in a small `config.json` in your user config folder.
- **Network:** Nebula only talks to `accounts.spotify.com`, `api.spotify.com` and Spotify's image CDN. There are no analytics.
- **Sign out:** the power icon in the bottom right signs you out and deletes the stored token.

## Limits

- **No SoundCloud yet.** SoundCloud only offers an embedded web player, which would mean bundling a browser engine and defeat the point of a light app.
- **No beat-reactive visuals.** Spotify doesn't give apps access to the audio, and it shut off its tempo/beat data for new apps in 2024.

## Code map

| File | What it does |
|---|---|
| `src/main.rs` | Window setup, OS blur, generated app icon |
| `src/ui.rs` | Everything you see: title bar, player, mini player, setup screen, icons |
| `src/spotify.rs` | Spotify login (PKCE), token refresh, player API, link parsing |
| `src/worker.rs` | Background thread that talks to Spotify so the window never freezes |
| `src/theme.rs` | The six themes |
| `src/config.rs` | Settings file |

## License

MIT
