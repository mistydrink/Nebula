use eframe::egui::Color32;

#[derive(Clone, Copy)]
pub struct Theme {
    pub name: &'static str,
    /// window gradient, top → bottom
    pub bg_top: Color32,
    pub bg_bottom: Color32,
    /// soft glow blob in the top-right corner
    pub glow: Color32,
    pub accent: Color32,
    /// text/icons drawn on top of `accent`
    pub on_accent: Color32,
    pub text: Color32,
    pub dim: Color32,
    /// glass panels and controls
    pub panel: Color32,
    pub border: Color32,
    pub dark: bool,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}
const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    Color32::from_rgba_premultiplied(
        (r as u16 * a as u16 / 255) as u8,
        (g as u16 * a as u16 / 255) as u8,
        (b as u16 * a as u16 / 255) as u8,
        a,
    )
}

pub const THEMES: [Theme; 6] = [
    Theme {
        name: "Nebula",
        bg_top: rgb(32, 14, 64),
        bg_bottom: rgb(11, 6, 24),
        glow: rgba(168, 85, 247, 90),
        accent: rgb(139, 92, 246),
        on_accent: Color32::WHITE,
        text: rgb(245, 243, 255),
        dim: rgb(196, 181, 253),
        panel: rgba(255, 255, 255, 18),
        border: rgba(255, 255, 255, 34),
        dark: true,
    },
    Theme {
        name: "Aurora",
        bg_top: rgb(8, 42, 46),
        bg_bottom: rgb(5, 14, 22),
        glow: rgba(45, 212, 191, 80),
        accent: rgb(45, 212, 191),
        on_accent: rgb(4, 30, 30),
        text: rgb(236, 254, 255),
        dim: rgb(153, 246, 228),
        panel: rgba(255, 255, 255, 16),
        border: rgba(255, 255, 255, 30),
        dark: true,
    },
    Theme {
        name: "Ember",
        bg_top: rgb(64, 14, 30),
        bg_bottom: rgb(22, 6, 12),
        glow: rgba(251, 113, 133, 85),
        accent: rgb(244, 63, 94),
        on_accent: Color32::WHITE,
        text: rgb(255, 241, 242),
        dim: rgb(253, 164, 175),
        panel: rgba(255, 255, 255, 16),
        border: rgba(255, 255, 255, 30),
        dark: true,
    },
    Theme {
        name: "Ocean",
        bg_top: rgb(12, 30, 70),
        bg_bottom: rgb(5, 10, 26),
        glow: rgba(56, 189, 248, 80),
        accent: rgb(56, 152, 248),
        on_accent: Color32::WHITE,
        text: rgb(240, 249, 255),
        dim: rgb(147, 197, 253),
        panel: rgba(255, 255, 255, 16),
        border: rgba(255, 255, 255, 30),
        dark: true,
    },
    Theme {
        name: "Graphite",
        bg_top: rgb(40, 40, 46),
        bg_bottom: rgb(14, 14, 17),
        glow: rgba(255, 255, 255, 26),
        accent: rgb(228, 228, 231),
        on_accent: rgb(18, 18, 20),
        text: rgb(250, 250, 250),
        dim: rgb(161, 161, 170),
        panel: rgba(255, 255, 255, 14),
        border: rgba(255, 255, 255, 28),
        dark: true,
    },
    Theme {
        name: "Lavender",
        bg_top: rgb(245, 240, 255),
        bg_bottom: rgb(226, 214, 252),
        glow: rgba(192, 132, 252, 70),
        accent: rgb(124, 58, 237),
        on_accent: Color32::WHITE,
        text: rgb(30, 16, 56),
        dim: rgb(98, 76, 140),
        panel: rgba(255, 255, 255, 120),
        border: rgba(91, 33, 182, 40),
        dark: false,
    },
];
