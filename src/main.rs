//! Nebula: a tiny purple-glass Spotify player for macOS and Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")] // no console window on Windows

mod config;
mod spotify;
mod theme;
mod ui;
mod worker;

use eframe::egui;

fn main() -> eframe::Result {
    let compact = config::Config::load().compact;
    let viewport = egui::ViewportBuilder::default()
        .with_title("Nebula")
        .with_app_id("nebula")
        .with_inner_size(if compact {
            ui::COMPACT_SIZE
        } else {
            ui::FULL_SIZE
        })
        // Resizable at the OS level, even though nothing in our UI lets you drag an edge
        // (there's no OS border to grab with decorations off). A plain `false` here is what
        // makes Windows refuse to move the window onto a second monitor with a different
        // display scale: Windows needs to resize the window as part of that move, and a
        // non-resizable window blocks it, so the drag just gets stuck partway or not at all.
        // The app still keeps a fixed *logical* size itself; see the DPI-change handling
        // in ui.rs, which reasserts that size after a move changes the scale factor.
        .with_resizable(true)
        .with_decorations(false) // we draw our own macOS-style title bar on every OS
        .with_transparent(true)
        .with_icon(std::sync::Arc::new(icon()));
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow, // OpenGL: smaller and lighter than wgpu
        ..Default::default()
    };
    eframe::run_native(
        "Nebula",
        options,
        Box::new(|cc| {
            let glass = apply_glass(cc);
            Ok(Box::new(ui::NebulaApp::new(cc, glass)))
        }),
    )
}

/// Real OS blur behind the window: vibrancy on macOS, Mica (Windows 11) or Acrylic (Windows 10).
fn apply_glass(cc: &eframe::CreationContext<'_>) -> bool {
    #[cfg(target_os = "macos")]
    {
        use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial, NSVisualEffectState};
        return apply_vibrancy(
            cc,
            NSVisualEffectMaterial::HudWindow,
            Some(NSVisualEffectState::Active),
            Some(16.0),
        )
        .is_ok();
    }
    #[cfg(target_os = "windows")]
    {
        use window_vibrancy::{apply_acrylic, apply_mica};
        return apply_mica(cc, Some(true)).is_ok()
            || apply_acrylic(cc, Some((18, 10, 40, 140))).is_ok();
    }
    #[allow(unreachable_code)]
    {
        let _ = cc;
        false
    }
}

/// App icon: the black hole, rendered at startup so there's no image file to ship.
fn icon() -> egui::IconData {
    let n = 64usize;
    let mut rgba = vec![0u8; n * n * 4];
    let c = (n as f32 - 1.0) / 2.0;
    for y in 0..n {
        for x in 0..n {
            let (dx, dy) = (x as f32 - c, y as f32 - c);
            let d = (dx * dx + dy * dy).sqrt() / c; // 0 center → 1 edge
                                                    // rounded-square background (macOS icon shape)
            let ax = (dx.abs() / c).powf(5.0) + (dy.abs() / c).powf(5.0);
            if ax > 1.0 {
                continue;
            }
            let t = y as f32 / n as f32;
            let mut col = [32.0 - 20.0 * t, 14.0 - 8.0 * t, 64.0 - 40.0 * t];
            let ring = (-((d - 0.34) / 0.05).powi(2)).exp();
            let glow = (-((d - 0.34) / 0.22).powi(2)).exp() * 0.6;
            for (i, k) in [168.0, 85.0, 247.0].iter().enumerate() {
                col[i] += k * glow + 255.0 * ring * 0.9;
            }
            if d < 0.3 {
                col = [0.0, 0.0, 0.0];
            }
            let o = (y * n + x) * 4;
            rgba[o] = col[0].min(255.0) as u8;
            rgba[o + 1] = col[1].min(255.0) as u8;
            rgba[o + 2] = col[2].min(255.0) as u8;
            rgba[o + 3] = 255;
        }
    }
    egui::IconData {
        rgba,
        width: n as u32,
        height: n as u32,
    }
}
