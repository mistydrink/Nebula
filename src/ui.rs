//! The window: a frameless macOS-style glass player drawn by hand with egui's painter,
//! so it looks the same on macOS and Windows.

use crate::config::Config;
use crate::spotify::{parse_link, Device, Playback, REDIRECT_URI};
use crate::theme::{Theme, THEMES};
use crate::worker::{self, Cmd, Evt, Worker};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Mesh, Pos2, Rect, Response, Sense,
    Shape, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2,
};
use std::time::{Duration, Instant};

pub const FULL_SIZE: Vec2 = vec2(360.0, 668.0);
pub const COMPACT_SIZE: Vec2 = vec2(360.0, 128.0);
const RADIUS: u8 = 16;
const TITLE_H: f32 = 40.0;

pub struct NebulaApp {
    cfg: Config,
    worker: Worker,
    signed_in: bool,
    logging_in: bool,
    state: Option<Playback>,
    art: Option<(String, TextureHandle)>,
    devices: Vec<Device>,
    show_devices: bool,
    toast: Option<(String, Instant)>,
    no_device: bool,
    seek_drag: Option<f32>,
    vol_drag: Option<f32>,
    vol_sent: Instant,
    client_input: String,
    focused: bool,
    applied_theme: Option<usize>,
    /// The display scale factor we last saw. A change means the window just moved to a
    /// monitor with a different scale (e.g. 100% vs 150%), which is also the one time we
    /// have to actively re-assert our logical size on Windows — see `ui()`.
    last_scale: f32,
    play_after: Option<Instant>,
    /// Set when the OS blur (macOS vibrancy / Windows Mica or Acrylic) is active,
    /// so the painted background can be see-through.
    glass: bool,
    /// `NEBULA_DEMO=1`: fake player state, no network. For screenshots and trying the UI.
    demo: bool,
}

impl NebulaApp {
    pub fn new(cc: &eframe::CreationContext<'_>, glass: bool) -> Self {
        let mut cfg = Config::load();
        let demo = std::env::var("NEBULA_DEMO").is_ok_and(|v| v != "setup" && !v.is_empty());
        if let Ok(th) = std::env::var("NEBULA_THEME") {
            cfg.theme = th.parse().unwrap_or(0);
        }
        install_fonts(&cc.egui_ctx);
        let worker = worker::spawn(cc.egui_ctx.clone(), cfg.client_id.clone());
        if cfg.compact {
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::InnerSize(COMPACT_SIZE));
        }
        let mut app = NebulaApp {
            client_input: cfg.client_id.clone(),
            cfg,
            worker,
            signed_in: false,
            logging_in: false,
            state: None,
            art: None,
            devices: vec![],
            show_devices: false,
            toast: None,
            no_device: false,
            seek_drag: None,
            vol_drag: None,
            vol_sent: Instant::now(),
            focused: true,
            applied_theme: None,
            last_scale: 0.0,
            play_after: None,
            glass,
            demo,
        };
        if demo {
            app.signed_in = true;
            app.state = Some(demo_state());
        }
        app
    }

    fn t(&self) -> Theme {
        THEMES[self.cfg.theme % THEMES.len()]
    }

    fn send(&self, c: Cmd) {
        if self.demo {
            return;
        }
        let _ = self.worker.tx.send(c);
    }

    fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn drain(&mut self, ctx: &egui::Context) {
        while let Ok(e) = self.worker.rx.try_recv() {
            if self.demo {
                continue;
            }
            match e {
                Evt::SignedIn(v) => {
                    self.signed_in = v;
                    self.logging_in = false;
                }
                Evt::LoggingIn => self.logging_in = true,
                Evt::State(s) => {
                    if s.as_ref().is_some_and(|s| s.device.is_some()) {
                        self.no_device = false;
                    }
                    self.state = s;
                }
                Evt::Art(url, img) => {
                    let tex = ctx.load_texture("art", img, TextureOptions::LINEAR);
                    self.art = Some((url, tex));
                }
                Evt::Devices(d) => self.devices = d,
                Evt::Error(m) => self.toast(m),
                Evt::NoDevice => {
                    self.no_device = true;
                    self.send(Cmd::Devices);
                }
            }
        }
    }

    /// Progress right now, moving the bar forward between polls.
    fn progress(&self) -> (u64, u64) {
        let Some(s) = &self.state else { return (0, 0) };
        let dur = s.track.as_ref().map(|t| t.duration_ms).unwrap_or(0);
        let mut p = s.progress_ms;
        if s.is_playing {
            if let Some(f) = s.fetched {
                p += f.elapsed().as_millis() as u64;
            }
        }
        (p.min(dur), dur)
    }

    fn play_link(&mut self) {
        let link = self.cfg.link.trim().to_string();
        if link.contains("soundcloud.com") {
            self.toast("SoundCloud links aren't supported yet. Paste a Spotify link.");
            return;
        }
        match parse_link(&link) {
            Some(target) => {
                let dev = self
                    .state
                    .as_ref()
                    .and_then(|s| s.device.as_ref())
                    .and_then(|d| d.id.clone());
                self.send(Cmd::Play(target, dev));
                self.cfg.save();
            }
            None => self
                .toast("That isn't a Spotify link. Use a playlist, album, artist or track link."),
        }
    }

    fn toggle(&mut self) {
        let playing = self.state.as_ref().map(|s| s.is_playing).unwrap_or(false);
        if self.state.is_none() {
            self.play_link();
            return;
        }
        // update the button immediately; the next poll confirms it
        let now = self.progress_now();
        if let Some(s) = &mut self.state {
            s.progress_ms = now;
            s.fetched = Some(Instant::now());
            s.is_playing = !playing;
        }
        self.send(Cmd::Toggle(!playing));
    }
    fn progress_now(&self) -> u64 {
        self.progress().0
    }
}

impl eframe::App for NebulaApp {
    fn clear_color(&self, _v: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.drain(&ctx);

        let focused = self.demo || ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if focused != self.focused {
            self.focused = focused;
            self.send(Cmd::Focused(focused));
        }
        if self.applied_theme != Some(self.cfg.theme) {
            apply_visuals(&ctx, &self.t());
            self.applied_theme = Some(self.cfg.theme);
        }

        // Moving the window to a monitor with a different display scale changes this.
        // On Windows, the OS resizes the window's pixel size to match (that's also why the
        // window has to stay OS-resizable at all, see main.rs); without this, the window
        // would end up the wrong physical size on the new monitor. We just reassert our
        // intended logical size every time the scale changes, which keeps it looking right
        // on both sides of the move. The first frame only records the starting scale.
        let scale = ctx.input(|i| i.viewport().native_pixels_per_point).unwrap_or_else(|| ctx.pixels_per_point());
        if self.last_scale == 0.0 {
            self.last_scale = scale;
        } else if (scale - self.last_scale).abs() > 0.001 {
            self.last_scale = scale;
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(if self.cfg.compact { COMPACT_SIZE } else { FULL_SIZE }));
        }
        if let Some(at) = self.play_after {
            if Instant::now() >= at {
                self.play_after = None;
                self.play_link();
            } else {
                ctx.request_repaint_after(at - Instant::now());
            }
        }

        // keyboard shortcuts (ignored while typing)
        if self.signed_in && !ctx.egui_wants_keyboard_input() {
            let (space, right, left) = ctx.input(|i| {
                (
                    i.key_pressed(egui::Key::Space),
                    i.key_pressed(egui::Key::ArrowRight),
                    i.key_pressed(egui::Key::ArrowLeft),
                )
            });
            if space {
                self.toggle();
            }
            if right {
                self.send(Cmd::Next);
            }
            if left {
                self.send(Cmd::Prev);
            }
        }

        let full = ui.max_rect();
        let t = self.t();
        paint_background(ui.painter(), full, &t, self.glass);
        self.title_bar(ui, full);

        let body = Rect::from_min_max(
            pos2(full.left() + 20.0, full.top() + TITLE_H),
            pos2(full.right() - 20.0, full.bottom() - 16.0),
        );
        if !self.signed_in {
            self.setup_screen(ui, body);
        } else if self.cfg.compact {
            self.compact(ui, full);
        } else {
            self.player(ui, body);
        }

        self.paint_toast(ui, full);

        if self.state.as_ref().is_some_and(|s| s.is_playing) {
            // cheap: 2 frames a second to move the progress bar
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        if let Some((_, at)) = &self.toast {
            if at.elapsed() < Duration::from_secs(7) {
                ctx.request_repaint_after(Duration::from_millis(200));
            }
        }
    }
}

// =====================================================================
// title bar
// =====================================================================
impl NebulaApp {
    fn title_bar(&mut self, ui: &mut egui::Ui, full: Rect) {
        let ctx = ui.ctx().clone();
        let t = self.t();
        let bar = Rect::from_min_size(full.min, vec2(full.width(), TITLE_H));
        let drag = ui.interact(bar, ui.scope_id().with("titlebar"), Sense::click_and_drag());
        if drag.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }

        let lights = [
            (Color32::from_rgb(255, 95, 87), "close"),
            (Color32::from_rgb(254, 188, 46), "minimize"),
            (Color32::from_rgb(40, 200, 64), "compact"),
        ];
        let group =
            Rect::from_min_size(pos2(full.left() + 10.0, full.top() + 8.0), vec2(66.0, 24.0));
        let hovering_group = ui.rect_contains_pointer(group);
        for (i, (col, what)) in lights.iter().enumerate() {
            let c = pos2(full.left() + 20.0 + i as f32 * 20.0, full.top() + 20.0);
            let r = Rect::from_center_size(c, vec2(16.0, 16.0));
            let resp = ui.interact(r, ui.scope_id().with(*what), Sense::click());
            let p = ui.painter();
            let fill = if self.focused || hovering_group {
                *col
            } else {
                Color32::from_gray(if t.dark { 90 } else { 200 })
            };
            p.circle_filled(c, 6.0, fill);
            p.circle_stroke(c, 6.0, Stroke::new(0.5, Color32::from_black_alpha(50)));
            if hovering_group {
                let g = Color32::from_black_alpha(150);
                let s = Stroke::new(1.3, g);
                match i {
                    0 => {
                        p.line_segment([c + vec2(-2.5, -2.5), c + vec2(2.5, 2.5)], s);
                        p.line_segment([c + vec2(2.5, -2.5), c + vec2(-2.5, 2.5)], s);
                    }
                    1 => {
                        p.line_segment([c + vec2(-3.0, 0.0), c + vec2(3.0, 0.0)], s);
                    }
                    _ => {
                        // compact ⇄ full, like the green zoom button
                        p.add(Shape::convex_polygon(
                            vec![
                                c + vec2(-3.0, 1.0),
                                c + vec2(-3.0, -3.0),
                                c + vec2(1.0, -3.0),
                            ],
                            g,
                            Stroke::NONE,
                        ));
                        p.add(Shape::convex_polygon(
                            vec![c + vec2(3.0, -1.0), c + vec2(3.0, 3.0), c + vec2(-1.0, 3.0)],
                            g,
                            Stroke::NONE,
                        ));
                    }
                }
            }
            if resp.clicked() {
                match i {
                    0 => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                    1 => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
                    _ => {
                        self.cfg.compact = !self.cfg.compact;
                        self.cfg.save();
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(
                            if self.cfg.compact {
                                COMPACT_SIZE
                            } else {
                                FULL_SIZE
                            },
                        ));
                    }
                }
            }
            resp.on_hover_text(match i {
                0 => "Close",
                1 => "Minimize",
                _ => {
                    if self.cfg.compact {
                        "Full player"
                    } else {
                        "Mini player"
                    }
                }
            });
        }
        if !self.cfg.compact || !self.signed_in {
            ui.painter().text(
                pos2(full.center().x, full.top() + 20.0),
                Align2::CENTER_CENTER,
                "Nebula",
                FontId::proportional(13.0),
                t.dim.gamma_multiply(0.85),
            );
        }
    }
}

// =====================================================================
// setup / sign-in
// =====================================================================
impl NebulaApp {
    fn setup_screen(&mut self, ui: &mut egui::Ui, body: Rect) {
        let t = self.t();
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let mut y = body.top() + 18.0;
        paint_black_hole(&p, pos2(body.center().x, y + 52.0), 34.0, &t);
        y += 120.0;
        p.text(
            pos2(body.center().x, y),
            Align2::CENTER_CENTER,
            "Connect Spotify",
            FontId::proportional(22.0),
            t.text,
        );
        y += 26.0;
        p.text(
            pos2(body.center().x, y),
            Align2::CENTER_CENTER,
            "One-time setup, about two minutes.",
            FontId::proportional(13.5),
            t.dim,
        );
        y += 28.0;

        let steps: [(&str, &str); 3] = [
            (
                "1",
                "Create an app on the Spotify Developer Dashboard. Tick Web API.",
            ),
            ("2", "Add this exact Redirect URI to the app:"),
            ("3", "Paste the app's Client ID here:"),
        ];
        for (n, text) in steps {
            let c = pos2(body.left() + 11.0, y + 9.0);
            p.circle_filled(c, 11.0, t.panel);
            p.circle_stroke(c, 11.0, Stroke::new(1.0, t.border));
            p.text(
                c,
                Align2::CENTER_CENTER,
                n,
                FontId::proportional(12.0),
                t.text,
            );
            let g = layout(&p, text, 13.5, t.text, body.width() - 34.0, 3);
            let h = g.size().y;
            p.galley(pos2(body.left() + 32.0, y), g, t.text);
            y += h.max(18.0) + 8.0;
            match n {
                "1" => {
                    let r = Rect::from_min_size(
                        pos2(body.left() + 32.0, y),
                        vec2(body.width() - 32.0, 34.0),
                    );
                    if pill_button(ui, r, "Open the Developer Dashboard", &t, false).clicked() {
                        let _ = open::that_detached("https://developer.spotify.com/dashboard");
                    }
                    y += 46.0;
                }
                "2" => {
                    let r = Rect::from_min_size(
                        pos2(body.left() + 32.0, y),
                        vec2(body.width() - 32.0, 34.0),
                    );
                    let resp = ui.interact(r, ui.scope_id().with("copy-uri"), Sense::click());
                    p.rect_filled(
                        r,
                        CornerRadius::same(10),
                        if resp.hovered() {
                            t.panel.gamma_multiply(1.8)
                        } else {
                            t.panel
                        },
                    );
                    p.rect_stroke(
                        r,
                        CornerRadius::same(10),
                        Stroke::new(1.0, t.border),
                        StrokeKind::Inside,
                    );
                    p.text(
                        r.left_center() + vec2(12.0, 0.0),
                        Align2::LEFT_CENTER,
                        REDIRECT_URI,
                        FontId::monospace(12.0),
                        t.text,
                    );
                    p.text(
                        r.right_center() - vec2(12.0, 0.0),
                        Align2::RIGHT_CENTER,
                        "Copy",
                        FontId::proportional(12.5),
                        t.accent_text(),
                    );
                    if resp.clicked() {
                        ctx.copy_text(REDIRECT_URI.to_string());
                        self.toast("Copied the Redirect URI");
                    }
                    y += 46.0;
                }
                _ => {
                    let r = Rect::from_min_size(
                        pos2(body.left() + 32.0, y),
                        vec2(body.width() - 32.0, 36.0),
                    );
                    p.rect_filled(r, CornerRadius::same(10), t.panel);
                    p.rect_stroke(
                        r,
                        CornerRadius::same(10),
                        Stroke::new(1.0, t.border),
                        StrokeKind::Inside,
                    );
                    ui.put(
                        r.shrink2(vec2(10.0, 6.0)),
                        egui::TextEdit::singleline(&mut self.client_input)
                            .hint_text("e.g. 3f9a1c…")
                            .frame(egui::Frame::NONE)
                            .font(FontId::monospace(13.0))
                            .align(Align2::LEFT_CENTER),
                    );
                    y += 48.0;
                }
            }
        }

        let r = Rect::from_min_size(pos2(body.left(), y + 4.0), vec2(body.width(), 44.0));
        let label = if self.logging_in {
            "Finish signing in in your browser…"
        } else {
            "Connect Spotify"
        };
        let ready = self.client_input.trim().len() >= 16 && !self.logging_in;
        if pill_button(ui, r, label, &t, true).clicked() && ready {
            self.cfg.client_id = self.client_input.trim().to_string();
            self.cfg.save();
            self.send(Cmd::SetClientId(self.cfg.client_id.clone()));
            self.send(Cmd::Login);
        }
        let note = "Needs Spotify Premium. Nebula controls your Spotify app; it doesn't stream audio itself. Your login stays in this computer's keychain.";
        let g = layout(&p, note, 11.5, t.dim, body.width(), 4);
        p.galley(pos2(body.left(), r.bottom() + 14.0), g, t.dim);
    }
}

// =====================================================================
// full player
// =====================================================================
impl NebulaApp {
    fn player(&mut self, ui: &mut egui::Ui, body: Rect) {
        let t = self.t();
        let p = ui.painter().clone();
        let mut y = body.top() + 6.0;

        // ---- album art ----
        let side = body.width().min(288.0);
        let art = Rect::from_center_size(pos2(body.center().x, y + side / 2.0), vec2(side, side));
        // soft shadow
        for i in 1..=6 {
            let f = i as f32;
            p.rect_filled(
                art.expand(f * 2.2).translate(vec2(0.0, 6.0)),
                CornerRadius::same((RADIUS as f32 + f * 2.0) as u8),
                Color32::from_black_alpha(10),
            );
        }
        match &self.art {
            Some((url, tex))
                if self
                    .state
                    .as_ref()
                    .and_then(|s| s.track.as_ref())
                    .and_then(|t| t.art_url.as_ref())
                    == Some(url) =>
            {
                egui::Image::new((tex.id(), art.size()))
                    .corner_radius(CornerRadius::same(RADIUS))
                    .paint_at(ui, art);
            }
            _ => {
                p.rect_filled(
                    art,
                    CornerRadius::same(RADIUS),
                    if t.dark {
                        Color32::from_black_alpha(70)
                    } else {
                        t.panel
                    },
                );
                paint_black_hole(&p, art.center(), side * 0.17, &t);
            }
        }
        p.rect_stroke(
            art,
            CornerRadius::same(RADIUS),
            Stroke::new(1.0, t.border),
            StrokeKind::Inside,
        );
        y = art.bottom() + 20.0;

        // ---- title / artist ----
        let (title, artist) = match self.state.as_ref().and_then(|s| s.track.as_ref()) {
            Some(tr) => (tr.name.clone(), tr.artists.clone()),
            None if self.no_device => (
                "Spotify isn't open".to_string(),
                "Open it on this computer to start playing".to_string(),
            ),
            None => (
                "Nothing playing".to_string(),
                "Paste a playlist link below and press play".to_string(),
            ),
        };
        let g = layout(&p, &title, 19.0, t.text, body.width(), 1);
        p.galley(pos2(body.left(), y), g, t.text);
        y += 26.0;
        let g = layout(&p, &artist, 14.0, t.dim, body.width(), 1);
        p.galley(pos2(body.left(), y), g, t.dim);
        y += 30.0;

        // ---- progress ----
        let (prog, dur) = self.progress();
        let bar = Rect::from_min_size(pos2(body.left(), y), vec2(body.width(), 16.0));
        let resp = ui.interact(bar, ui.scope_id().with("seek"), Sense::click_and_drag());
        let frac_at = |x: f32| ((x - bar.left()) / bar.width()).clamp(0.0, 1.0);
        if let Some(pos) = resp.interact_pointer_pos() {
            if resp.dragged() || resp.is_pointer_button_down_on() {
                self.seek_drag = Some(frac_at(pos.x));
            }
        }
        if (resp.drag_stopped() || resp.clicked()) && dur > 0 {
            if let Some(f) = self.seek_drag.take() {
                let ms = (f as f64 * dur as f64) as u64;
                if let Some(s) = &mut self.state {
                    s.progress_ms = ms;
                    s.fetched = Some(Instant::now());
                }
                self.send(Cmd::Seek(ms));
            }
        }
        let frac = self.seek_drag.unwrap_or(if dur > 0 {
            prog as f32 / dur as f32
        } else {
            0.0
        });
        let active = resp.hovered() || self.seek_drag.is_some();
        slider_track(&p, bar, frac, active, &t);
        y += 20.0;
        let shown = self
            .seek_drag
            .map(|f| (f as f64 * dur as f64) as u64)
            .unwrap_or(prog);
        p.text(
            pos2(body.left(), y),
            Align2::LEFT_TOP,
            fmt_time(shown),
            FontId::monospace(11.5),
            t.dim,
        );
        p.text(
            pos2(body.right(), y),
            Align2::RIGHT_TOP,
            fmt_time(dur),
            FontId::monospace(11.5),
            t.dim,
        );
        y += 28.0;

        // ---- controls ----
        let cy = y + 28.0;
        let cx = body.center().x;
        let playing = self.state.as_ref().is_some_and(|s| s.is_playing);
        let shuffle = self.state.as_ref().is_some_and(|s| s.shuffle);
        let repeat = self
            .state
            .as_ref()
            .map(|s| s.repeat.clone())
            .unwrap_or_else(|| "off".into());

        if icon_button(
            ui,
            pos2(cx - 130.0, cy),
            18.0,
            "shuffle",
            &t,
            shuffle,
            icon_shuffle,
        )
        .clicked()
        {
            if let Some(s) = &mut self.state {
                s.shuffle = !shuffle;
            }
            self.send(Cmd::Shuffle(!shuffle));
        }
        if icon_button(
            ui,
            pos2(cx - 68.0, cy),
            22.0,
            "prev",
            &t,
            false,
            |p, c, col| icon_skip(p, c, col, false),
        )
        .clicked()
        {
            self.send(Cmd::Prev);
        }
        // big play/pause
        let pr = Rect::from_center_size(pos2(cx, cy), vec2(62.0, 62.0));
        let presp = ui.interact(pr, ui.scope_id().with("play"), Sense::click());
        let scale = if presp.is_pointer_button_down_on() {
            0.94
        } else if presp.hovered() {
            1.04
        } else {
            1.0
        };
        p.circle_filled(
            pos2(cx, cy + 4.0),
            31.0 * scale,
            Color32::from_black_alpha(40),
        );
        p.circle_filled(pos2(cx, cy), 31.0 * scale, t.accent);
        if playing {
            icon_pause(&p, pos2(cx, cy), t.on_accent, 1.0);
        } else {
            icon_play(&p, pos2(cx + 2.0, cy), t.on_accent, 1.0);
        }
        if presp.clicked() {
            self.toggle();
        }
        presp.on_hover_text(if playing {
            "Pause (Space)"
        } else {
            "Play (Space)"
        });
        if icon_button(
            ui,
            pos2(cx + 68.0, cy),
            22.0,
            "next",
            &t,
            false,
            |p, c, col| icon_skip(p, c, col, true),
        )
        .clicked()
        {
            self.send(Cmd::Next);
        }
        let rep_on = repeat != "off";
        if icon_button(
            ui,
            pos2(cx + 130.0, cy),
            18.0,
            "repeat",
            &t,
            rep_on,
            icon_repeat,
        )
        .clicked()
        {
            let next = match repeat.as_str() {
                "off" => "context",
                "context" => "track",
                _ => "off",
            };
            if let Some(s) = &mut self.state {
                s.repeat = next.into();
            }
            self.send(Cmd::Repeat(next.into()));
        }
        if repeat == "track" {
            p.text(
                pos2(cx + 140.0, cy - 10.0),
                Align2::CENTER_CENTER,
                "1",
                FontId::proportional(9.5),
                t.accent_text(),
            );
        }
        y = cy + 46.0;

        // ---- volume (or a prompt to open Spotify when nothing can play) ----
        let needs_app = self.no_device
            && self
                .state
                .as_ref()
                .and_then(|s| s.device.as_ref())
                .is_none();
        if needs_app {
            let r = Rect::from_min_size(pos2(body.left(), y - 6.0), vec2(body.width(), 32.0));
            if pill_button(ui, r, "Open Spotify on this computer", &t, false).clicked() {
                let _ = open::that_detached("spotify:");
                self.toast("Opening Spotify… your playlist starts in a few seconds.");
                self.play_after = Some(Instant::now() + Duration::from_secs(5));
                self.no_device = false;
            }
        }
        let vol_supported = self
            .state
            .as_ref()
            .and_then(|s| s.device.as_ref())
            .map(|d| d.supports_volume)
            .unwrap_or(true);
        if vol_supported && !needs_app {
            let vol = self.state.as_ref().and_then(|s| s.volume).unwrap_or(50) as f32 / 100.0;
            icon_speaker(&p, pos2(body.left() + 8.0, y + 8.0), t.dim, 0.0);
            icon_speaker(&p, pos2(body.right() - 10.0, y + 8.0), t.dim, 1.0);
            let vb = Rect::from_min_max(
                pos2(body.left() + 28.0, y),
                pos2(body.right() - 32.0, y + 16.0),
            );
            let vr = ui.interact(vb, ui.scope_id().with("vol"), Sense::click_and_drag());
            if let Some(pos) = vr.interact_pointer_pos() {
                if vr.dragged() || vr.is_pointer_button_down_on() {
                    let f = ((pos.x - vb.left()) / vb.width()).clamp(0.0, 1.0);
                    self.vol_drag = Some(f);
                    // live volume while dragging, at most ~4 requests a second
                    if self.vol_sent.elapsed() > Duration::from_millis(250) {
                        self.vol_sent = Instant::now();
                        self.send(Cmd::Volume((f * 100.0).round() as u8));
                    }
                }
            }
            if vr.drag_stopped() || vr.clicked() {
                if let Some(f) = self.vol_drag.take() {
                    let v = (f * 100.0).round() as u8;
                    if let Some(s) = &mut self.state {
                        s.volume = Some(v);
                    }
                    self.send(Cmd::Volume(v));
                }
            }
            slider_track(
                &p,
                vb,
                self.vol_drag.unwrap_or(vol),
                vr.hovered() || self.vol_drag.is_some(),
                &t,
            );
        }
        y += 36.0;

        // ---- playlist link ----
        let lr = Rect::from_min_size(pos2(body.left(), y), vec2(body.width(), 42.0));
        p.rect_filled(lr, CornerRadius::same(12), t.panel);
        p.rect_stroke(
            lr,
            CornerRadius::same(12),
            Stroke::new(1.0, t.border),
            StrokeKind::Inside,
        );
        let btn = Rect::from_min_size(pos2(lr.right() - 66.0, lr.top() + 5.0), vec2(61.0, 32.0));
        let edit = ui.put(
            Rect::from_min_max(
                lr.min + vec2(12.0, 4.0),
                pos2(btn.left() - 6.0, lr.bottom() - 4.0),
            ),
            egui::TextEdit::singleline(&mut self.cfg.link)
                .hint_text("Paste a Spotify playlist link")
                .frame(egui::Frame::NONE)
                .font(FontId::proportional(13.0))
                .align(Align2::LEFT_CENTER),
        );
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if pill_button(ui, btn, "Play", &t, true).clicked() || enter {
            self.play_link();
        }
        let _ = y;

        // ---- footer: device, themes, sign out ----
        let fy = body.bottom() - 10.0;
        let dev_name = self
            .state
            .as_ref()
            .and_then(|s| s.device.as_ref())
            .map(|d| format!("on {}", d.name))
            .unwrap_or_else(|| "Choose device".into());
        let g = layout(&p, &dev_name, 12.0, t.dim, 130.0, 1);
        let dr = Rect::from_min_size(pos2(body.left(), fy - 10.0), vec2(g.size().x + 26.0, 22.0));
        let dresp = ui.interact(dr, ui.scope_id().with("devices"), Sense::click());
        if dresp.hovered() {
            p.rect_filled(dr.expand2(vec2(4.0, 2.0)), CornerRadius::same(8), t.panel);
        }
        icon_device(&p, pos2(dr.left() + 7.0, fy), t.dim);
        p.galley(pos2(dr.left() + 18.0, fy - g.size().y / 2.0), g, t.dim);
        if dresp.clicked() {
            self.show_devices = !self.show_devices;
            if self.show_devices {
                self.send(Cmd::Devices);
            }
        }
        dresp.on_hover_text("Choose where to play");

        // theme dots
        let n = THEMES.len();
        for (i, th) in THEMES.iter().enumerate() {
            let c = pos2(body.right() - 40.0 - (n - 1 - i) as f32 * 17.0, fy);
            let r = ui.interact(
                Rect::from_center_size(c, vec2(16.0, 16.0)),
                ui.scope_id().with(("theme", i)),
                Sense::click(),
            );
            p.circle_filled(c, 6.0, th.accent);
            p.circle_stroke(c, 6.0, Stroke::new(1.0, Color32::from_white_alpha(60)));
            if i == self.cfg.theme % n {
                p.circle_stroke(c, 8.5, Stroke::new(1.5, t.text));
            }
            if r.clicked() {
                self.cfg.theme = i;
                self.cfg.save();
            }
            r.on_hover_text(th.name);
        }
        // sign out
        let so = Rect::from_center_size(pos2(body.right() - 8.0, fy), vec2(18.0, 18.0));
        let sr = ui.interact(so, ui.scope_id().with("signout"), Sense::click());
        icon_power(&p, so.center(), if sr.hovered() { t.text } else { t.dim });
        if sr.clicked() {
            self.send(Cmd::Logout);
            self.art = None;
        }
        sr.on_hover_text("Sign out of Spotify");

        if self.show_devices {
            self.devices_popup(
                ui,
                Rect::from_min_max(
                    pos2(body.left(), body.top() + 180.0),
                    pos2(body.right(), fy - 18.0),
                ),
            );
        }
    }

    fn devices_popup(&mut self, ui: &mut egui::Ui, area: Rect) {
        let t = self.t();
        let rows = self.devices.len().max(1) as f32;
        let h = (rows * 38.0 + 44.0).min(area.height());
        let r = Rect::from_min_size(pos2(area.left(), area.bottom() - h), vec2(area.width(), h));
        let p = ui.painter().clone();
        // block clicks to what's underneath
        let _ = ui.interact(r, ui.scope_id().with("devpop-bg"), Sense::click());
        p.rect_filled(
            r.translate(vec2(0.0, 8.0)).expand(4.0),
            CornerRadius::same(16),
            Color32::from_black_alpha(60),
        );
        p.rect_filled(r, CornerRadius::same(14), solid(&t));
        p.rect_stroke(
            r,
            CornerRadius::same(14),
            Stroke::new(1.0, t.border),
            StrokeKind::Inside,
        );
        p.text(
            r.left_top() + vec2(14.0, 14.0),
            Align2::LEFT_TOP,
            "Play on",
            FontId::proportional(13.0),
            t.dim,
        );
        let mut y = r.top() + 38.0;
        if self.devices.is_empty() {
            p.text(
                pos2(r.left() + 14.0, y + 8.0),
                Align2::LEFT_TOP,
                "No devices. Open Spotify somewhere.",
                FontId::proportional(13.0),
                t.text,
            );
        }
        let mut pick = None;
        for d in &self.devices {
            let row = Rect::from_min_size(pos2(r.left() + 6.0, y), vec2(r.width() - 12.0, 34.0));
            let resp = ui.interact(row, ui.scope_id().with(("dev", &d.name)), Sense::click());
            if resp.hovered() {
                p.rect_filled(row, CornerRadius::same(9), t.panel);
            }
            let col = if d.is_active { t.accent_text() } else { t.text };
            p.text(
                row.left_center() + vec2(10.0, 0.0),
                Align2::LEFT_CENTER,
                &d.name,
                FontId::proportional(14.0),
                col,
            );
            p.text(
                row.right_center() - vec2(10.0, 0.0),
                Align2::RIGHT_CENTER,
                &d.kind,
                FontId::proportional(11.5),
                t.dim,
            );
            if resp.clicked() {
                pick = d.id.clone();
            }
            y += 38.0;
        }
        let picked = pick.is_some();
        if let Some(id) = pick {
            self.send(Cmd::Transfer(id));
            self.show_devices = false;
        }
        // click outside closes
        if ui.input(|i| i.pointer.any_click()) && !ui.rect_contains_pointer(r) && !picked {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                if pos.y < r.top() - 30.0 || pos.y > r.bottom() + 30.0 {
                    self.show_devices = false;
                }
            }
        }
    }

    // =====================================================================
    // mini player
    // =====================================================================
    fn compact(&mut self, ui: &mut egui::Ui, full: Rect) {
        let t = self.t();
        let p = ui.painter().clone();
        let art = Rect::from_min_size(
            pos2(full.left() + 16.0, full.top() + 38.0),
            vec2(64.0, 64.0),
        );
        match &self.art {
            Some((_, tex)) if self.state.as_ref().and_then(|s| s.track.as_ref()).is_some() => {
                egui::Image::new((tex.id(), art.size()))
                    .corner_radius(CornerRadius::same(10))
                    .paint_at(ui, art);
            }
            _ => {
                p.rect_filled(art, CornerRadius::same(10), Color32::from_black_alpha(60));
                paint_black_hole(&p, art.center(), 12.0, &t);
            }
        }
        let (title, artist) = match self.state.as_ref().and_then(|s| s.track.as_ref()) {
            Some(tr) => (tr.name.clone(), tr.artists.clone()),
            None => ("Nothing playing".into(), "Press play".into()),
        };
        let tx = art.right() + 12.0;
        let w = full.right() - 120.0 - tx;
        let g = layout(&p, &title, 14.5, t.text, w, 1);
        p.galley(pos2(tx, art.top() + 10.0), g, t.text);
        let g = layout(&p, &artist, 12.5, t.dim, w, 1);
        p.galley(pos2(tx, art.top() + 32.0), g, t.dim);

        let cy = art.center().y;
        let playing = self.state.as_ref().is_some_and(|s| s.is_playing);
        if icon_button(
            ui,
            pos2(full.right() - 96.0, cy),
            18.0,
            "c-prev",
            &t,
            false,
            |p, c, col| icon_skip(p, c, col, false),
        )
        .clicked()
        {
            self.send(Cmd::Prev);
        }
        let pc = pos2(full.right() - 58.0, cy);
        let pr = ui.interact(
            Rect::from_center_size(pc, vec2(40.0, 40.0)),
            ui.scope_id().with("c-play"),
            Sense::click(),
        );
        p.circle_filled(pc, 19.0, t.accent);
        if playing {
            icon_pause(&p, pc, t.on_accent, 0.7);
        } else {
            icon_play(&p, pc + vec2(1.5, 0.0), t.on_accent, 0.7);
        }
        if pr.clicked() {
            self.toggle();
        }
        if icon_button(
            ui,
            pos2(full.right() - 22.0, cy),
            18.0,
            "c-next",
            &t,
            false,
            |p, c, col| icon_skip(p, c, col, true),
        )
        .clicked()
        {
            self.send(Cmd::Next);
        }
        let (prog, dur) = self.progress();
        let bar = Rect::from_min_size(
            pos2(full.left() + 16.0, full.bottom() - 14.0),
            vec2(full.width() - 32.0, 3.0),
        );
        p.rect_filled(bar, CornerRadius::same(2), t.panel.gamma_multiply(1.6));
        if dur > 0 {
            let mut f = bar;
            f.set_width(bar.width() * prog as f32 / dur as f32);
            p.rect_filled(f, CornerRadius::same(2), t.accent);
        }
    }

    fn paint_toast(&mut self, ui: &mut egui::Ui, full: Rect) {
        let Some((msg, at)) = &self.toast else { return };
        let age = at.elapsed().as_secs_f32();
        if age > 7.0 {
            self.toast = None;
            return;
        }
        let t = self.t();
        let alpha = (1.0 - ((age - 6.0).max(0.0))).clamp(0.0, 1.0);
        let p = ui.painter();
        let g = layout(p, msg, 12.5, t.text, full.width() - 64.0, 3);
        let size = g.size() + vec2(24.0, 18.0);
        let y = if self.cfg.compact {
            full.top() + 6.0
        } else {
            full.top() + TITLE_H + 6.0
        };
        let r = Rect::from_min_size(pos2(full.center().x - size.x / 2.0, y), size);
        p.rect_filled(
            r.translate(vec2(0.0, 4.0)),
            CornerRadius::same(12),
            Color32::from_black_alpha((60.0 * alpha) as u8),
        );
        p.rect_filled(r, CornerRadius::same(12), solid(&t).gamma_multiply(alpha));
        p.rect_stroke(
            r,
            CornerRadius::same(12),
            Stroke::new(1.0, t.border.gamma_multiply(alpha)),
            StrokeKind::Inside,
        );
        p.galley(r.min + vec2(12.0, 9.0), g, t.text.gamma_multiply(alpha));
        if ui
            .interact(r, ui.scope_id().with("toast"), Sense::click())
            .clicked()
        {
            self.toast = None;
        }
    }
}

// =====================================================================
// drawing helpers
// =====================================================================

trait ThemeExt {
    fn accent_text(&self) -> Color32;
}
impl ThemeExt for Theme {
    /// accent color that stays readable on the window background
    fn accent_text(&self) -> Color32 {
        if self.dark {
            lerp_color(self.accent, Color32::WHITE, 0.35)
        } else {
            self.accent
        }
    }
}

fn solid(t: &Theme) -> Color32 {
    lerp_color(t.bg_top, t.bg_bottom, 0.4)
}

fn lerp_color(a: Color32, b: Color32, f: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * f).round() as u8;
    Color32::from_rgba_premultiplied(
        l(a.r(), b.r()),
        l(a.g(), b.g()),
        l(a.b(), b.b()),
        l(a.a(), b.a()),
    )
}

fn layout(
    p: &egui::Painter,
    text: &str,
    size: f32,
    color: Color32,
    width: f32,
    rows: usize,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_string(),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = width.max(10.0);
    job.wrap.max_rows = rows;
    job.wrap.break_anywhere = rows == 1;
    p.layout_job(job)
}

fn paint_background(p: &egui::Painter, r: Rect, t: &Theme, glass: bool) {
    // With OS blur active the tint is partly see-through; otherwise it's solid.
    let a = if glass { 205 } else { 255 };
    let top = t.bg_top.gamma_multiply(a as f32 / 255.0);
    let bottom = t.bg_bottom.gamma_multiply(a as f32 / 255.0);
    let rr = CornerRadius::same(RADIUS);
    // gradient: rounded rect clipped by drawing the gradient inside a slightly inset mesh
    p.rect_filled(r, rr, bottom);
    let mut mesh = Mesh::default();
    let inner = r.shrink2(vec2(0.0, RADIUS as f32));
    mesh.colored_vertex(inner.left_top(), top);
    mesh.colored_vertex(inner.right_top(), top);
    mesh.colored_vertex(inner.left_bottom(), bottom);
    mesh.colored_vertex(inner.right_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    p.add(Shape::mesh(mesh));
    // top band (rounded) in the top color
    p.rect_filled(
        Rect::from_min_max(r.min, pos2(r.right(), r.top() + RADIUS as f32 + 1.0)),
        CornerRadius {
            nw: RADIUS,
            ne: RADIUS,
            sw: 0,
            se: 0,
        },
        top,
    );
    // glow blob, top-right
    radial(p, pos2(r.right() - 40.0, r.top() + 60.0), 220.0, t.glow);
    radial(
        p,
        pos2(r.left() + 30.0, r.bottom() - 40.0),
        160.0,
        t.glow.gamma_multiply(0.45),
    );
    // glass edge
    p.rect_stroke(
        r.shrink(0.5),
        rr,
        Stroke::new(1.0, t.border),
        StrokeKind::Inside,
    );
}

/// Radial gradient blob drawn as a triangle fan.
fn radial(p: &egui::Painter, c: Pos2, radius: f32, col: Color32) {
    let mut m = Mesh::default();
    m.colored_vertex(c, col);
    let n = 48;
    for i in 0..=n {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        m.colored_vertex(c + vec2(a.cos(), a.sin()) * radius, Color32::TRANSPARENT);
    }
    for i in 1..=n as u32 {
        m.add_triangle(0, i, i + 1);
    }
    p.add(Shape::mesh(m));
}

/// The portfolio's black hole, as a tiny static logo.
fn paint_black_hole(p: &egui::Painter, c: Pos2, r: f32, t: &Theme) {
    radial(p, c, r * 3.2, t.accent.gamma_multiply(0.35));
    // tilted accretion disk
    let disk = |rx: f32, ry: f32, w: f32, col: Color32| {
        let pts: Vec<Pos2> = (0..=64)
            .map(|i| {
                let a = i as f32 / 64.0 * std::f32::consts::TAU;
                let (x, y) = (a.cos() * rx, a.sin() * ry);
                let rot = -0.35f32;
                c + vec2(x * rot.cos() - y * rot.sin(), x * rot.sin() + y * rot.cos())
            })
            .collect();
        p.add(Shape::line(pts, Stroke::new(w, col)));
    };
    disk(r * 2.3, r * 0.62, r * 0.18, t.accent.gamma_multiply(0.55));
    disk(
        r * 1.75,
        r * 0.48,
        r * 0.12,
        lerp_color(t.accent, Color32::WHITE, 0.5).gamma_multiply(0.8),
    );
    p.circle_filled(
        c,
        r * 1.08,
        Color32::from_rgba_premultiplied(250, 240, 255, 230),
    );
    p.circle_filled(c, r, Color32::BLACK);
}

fn slider_track(p: &egui::Painter, area: Rect, frac: f32, active: bool, t: &Theme) {
    let h = if active { 6.0 } else { 4.0 };
    let track = Rect::from_center_size(area.center(), vec2(area.width(), h));
    let cr = CornerRadius::same(4);
    p.rect_filled(
        track,
        cr,
        if t.dark {
            Color32::from_white_alpha(38)
        } else {
            Color32::from_black_alpha(30)
        },
    );
    let mut fill = track;
    fill.set_width((track.width() * frac).max(h));
    p.rect_filled(
        fill,
        cr,
        if active {
            t.accent_text()
        } else {
            t.text.gamma_multiply(0.85)
        },
    );
    if active {
        p.circle_filled(pos2(fill.right(), track.center().y), 7.0, t.text);
    }
}

fn pill_button(ui: &mut egui::Ui, r: Rect, label: &str, t: &Theme, primary: bool) -> Response {
    let resp = ui.interact(r, ui.scope_id().with(("pill", label)), Sense::click());
    let p = ui.painter();
    let cr = CornerRadius::same((r.height() / 2.0).min(12.0) as u8);
    let (fill, fg) = if primary {
        (
            if resp.hovered() {
                lerp_color(t.accent, Color32::WHITE, 0.12)
            } else {
                t.accent
            },
            t.on_accent,
        )
    } else {
        (
            if resp.hovered() {
                t.panel.gamma_multiply(1.9)
            } else {
                t.panel
            },
            t.text,
        )
    };
    p.rect_filled(r, cr, fill);
    if !primary {
        p.rect_stroke(r, cr, Stroke::new(1.0, t.border), StrokeKind::Inside);
    }
    p.text(
        r.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(14.0),
        fg,
    );
    resp
}

fn icon_button(
    ui: &mut egui::Ui,
    c: Pos2,
    size: f32,
    id: &str,
    t: &Theme,
    on: bool,
    draw: impl FnOnce(&egui::Painter, Pos2, Color32),
) -> Response {
    let r = Rect::from_center_size(c, vec2(size + 22.0, size + 22.0));
    let resp = ui.interact(r, ui.scope_id().with(id), Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        p.circle_filled(c, size * 0.5 + 11.0, t.panel);
    }
    let col = if on {
        t.accent_text()
    } else if resp.hovered() {
        t.text
    } else {
        t.text.gamma_multiply(0.82)
    };
    draw(p, c, col);
    if on {
        p.circle_filled(c + vec2(0.0, size * 0.5 + 7.0), 2.0, t.accent_text());
    }
    resp
}

fn icon_play(p: &egui::Painter, c: Pos2, col: Color32, s: f32) {
    let pts = vec![
        c + vec2(-7.0, -10.0) * s,
        c + vec2(11.0, 0.0) * s,
        c + vec2(-7.0, 10.0) * s,
    ];
    p.add(Shape::convex_polygon(pts, col, Stroke::new(2.0 * s, col)));
}
fn icon_pause(p: &egui::Painter, c: Pos2, col: Color32, s: f32) {
    let cr = CornerRadius::same(2);
    p.rect_filled(
        Rect::from_center_size(c + vec2(-5.5, 0.0) * s, vec2(5.5, 20.0) * s),
        cr,
        col,
    );
    p.rect_filled(
        Rect::from_center_size(c + vec2(5.5, 0.0) * s, vec2(5.5, 20.0) * s),
        cr,
        col,
    );
}
fn icon_skip(p: &egui::Painter, c: Pos2, col: Color32, forward: bool) {
    let d = if forward { 1.0 } else { -1.0 };
    let pts = vec![
        c + vec2(-6.0 * d, -8.0),
        c + vec2(5.0 * d, 0.0),
        c + vec2(-6.0 * d, 8.0),
    ];
    p.add(Shape::convex_polygon(pts, col, Stroke::new(1.5, col)));
    p.rect_filled(
        Rect::from_center_size(c + vec2(7.5 * d, 0.0), vec2(2.6, 16.0)),
        CornerRadius::same(1),
        col,
    );
}
fn arrow_head(p: &egui::Painter, tip: Pos2, dir: Vec2, col: Color32) {
    let d = dir.normalized();
    let n = vec2(-d.y, d.x);
    p.add(Shape::convex_polygon(
        vec![tip, tip - d * 4.5 + n * 3.2, tip - d * 4.5 - n * 3.2],
        col,
        Stroke::NONE,
    ));
}
fn icon_shuffle(p: &egui::Painter, c: Pos2, col: Color32) {
    let s = Stroke::new(1.8, col);
    let curve = |a: Pos2, b: Pos2| {
        let pts: Vec<Pos2> = (0..=12)
            .map(|i| {
                let f = i as f32 / 12.0;
                let e = f * f * (3.0 - 2.0 * f);
                pos2(a.x + (b.x - a.x) * f, a.y + (b.y - a.y) * e)
            })
            .collect();
        p.add(Shape::line(pts, s));
    };
    curve(c + vec2(-9.0, -5.5), c + vec2(6.0, 5.5));
    curve(c + vec2(-9.0, 5.5), c + vec2(6.0, -5.5));
    arrow_head(p, c + vec2(10.0, 5.5), vec2(1.0, 0.0), col);
    arrow_head(p, c + vec2(10.0, -5.5), vec2(1.0, 0.0), col);
}
fn icon_repeat(p: &egui::Painter, c: Pos2, col: Color32) {
    let s = Stroke::new(1.8, col);
    let r = Rect::from_center_size(c, vec2(17.0, 11.0));
    p.line_segment(
        [
            r.left_top() + vec2(3.0, 0.0),
            r.right_top() - vec2(1.0, 0.0),
        ],
        s,
    );
    p.line_segment(
        [
            r.right_top() + vec2(0.0, 0.0),
            r.right_bottom() - vec2(0.0, 3.0),
        ],
        s,
    );
    p.line_segment(
        [
            r.right_bottom() - vec2(3.0, 0.0),
            r.left_bottom() + vec2(1.0, 0.0),
        ],
        s,
    );
    p.line_segment([r.left_bottom(), r.left_top() + vec2(0.0, 3.0)], s);
    arrow_head(p, r.right_top() + vec2(3.5, 0.0), vec2(1.0, 0.0), col);
    arrow_head(p, r.left_bottom() - vec2(3.5, 0.0), vec2(-1.0, 0.0), col);
}
fn icon_speaker(p: &egui::Painter, c: Pos2, col: Color32, level: f32) {
    let pts = vec![
        c + vec2(-6.0, -2.5),
        c + vec2(-3.0, -2.5),
        c + vec2(1.0, -6.0),
        c + vec2(1.0, 6.0),
        c + vec2(-3.0, 2.5),
        c + vec2(-6.0, 2.5),
    ];
    p.add(Shape::convex_polygon(pts, col, Stroke::NONE));
    if level > 0.5 {
        let s = Stroke::new(1.4, col);
        for rad in [4.5f32, 7.5] {
            let arc: Vec<Pos2> = (0..=8)
                .map(|i| {
                    let a = -0.9 + 1.8 * i as f32 / 8.0;
                    c + vec2(1.5 + a.cos() * rad, a.sin() * rad)
                })
                .collect();
            p.add(Shape::line(arc, s));
        }
    }
}
fn icon_device(p: &egui::Painter, c: Pos2, col: Color32) {
    let r = Rect::from_center_size(c + vec2(0.0, -1.5), vec2(11.0, 7.5));
    p.rect_stroke(
        r,
        CornerRadius::same(1),
        Stroke::new(1.3, col),
        StrokeKind::Inside,
    );
    p.line_segment(
        [c + vec2(-6.5, 4.5), c + vec2(6.5, 4.5)],
        Stroke::new(1.3, col),
    );
}
fn icon_power(p: &egui::Painter, c: Pos2, col: Color32) {
    let s = Stroke::new(1.5, col);
    let arc: Vec<Pos2> = (0..=20)
        .map(|i| {
            let a = -1.0 + (std::f32::consts::TAU - 1.0) * i as f32 / 20.0
                - std::f32::consts::FRAC_PI_2
                + 0.5;
            c + vec2(a.cos(), a.sin()) * 6.0
        })
        .collect();
    p.add(Shape::line(arc, s));
    p.line_segment([c + vec2(0.0, -7.5), c + vec2(0.0, -1.5)], s);
}

fn fmt_time(ms: u64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

fn apply_visuals(ctx: &egui::Context, t: &Theme) {
    let mut v = if t.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.override_text_color = Some(t.text);
    v.panel_fill = Color32::TRANSPARENT;
    v.window_fill = solid(t);
    v.extreme_bg_color = Color32::TRANSPARENT;
    v.selection.bg_fill = t.accent.gamma_multiply(0.5);
    v.selection.stroke = Stroke::new(1.0, t.text);
    v.text_cursor.stroke = Stroke::new(2.0, t.accent_text());
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, t.border);
    v.window_corner_radius = CornerRadius::same(12);
    v.popup_shadow = egui::epaint::Shadow::NONE;
    ctx.set_visuals(v);
}

/// Use the OS UI font when we can find it (SF on macOS, Segoe UI on Windows),
/// so the app feels native; fall back to egui's built-in font.
fn install_fonts(ctx: &egui::Context) {
    let candidates: &[&str] = &[
        "/System/Library/Fonts/SFNS.ttf",
        "/System/Library/Fonts/SFNSText.ttf",
        "C:\\Windows\\Fonts\\segoeui.ttf",
    ];
    let Some(bytes) = candidates.iter().find_map(|p| std::fs::read(p).ok()) else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "system".into(),
        std::sync::Arc::new(egui::FontData::from_owned(bytes)),
    );
    if let Some(f) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        f.insert(0, "system".into());
    }
    ctx.set_fonts(fonts);
}

fn demo_state() -> Playback {
    use crate::spotify::Track;
    Playback {
        is_playing: true,
        progress_ms: 83_000,
        shuffle: true,
        repeat: "context".into(),
        volume: Some(64),
        device: Some(Device {
            id: Some("demo".into()),
            name: "MacBook Pro".into(),
            kind: "Computer".into(),
            is_active: true,
            volume_percent: Some(64),
            supports_volume: true,
        }),
        track: Some(Track {
            id: "demo".into(),
            name: "Event Horizon".into(),
            artists: "mist, The Accretion Disk".into(),
            album: "Gravity".into(),
            art_url: None,
            duration_ms: 214_000,
        }),
        fetched: Some(Instant::now()),
    }
}
