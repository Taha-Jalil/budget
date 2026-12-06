// theme.rs: the "paper ledger" look. Fonts, colours and a few small
// drawing helpers that every screen shares.
//
// Each category keeps one colour everywhere (dots, bars, labels), so you
// can recognise it at a glance on any screen.

use eframe::egui;
use egui::{Color32, CornerRadius, FontFamily, FontId, RichText, Stroke, TextStyle};

// ---------- fonts ----------

const INSTRUMENT_SANS: &[u8] = include_bytes!("../assets/fonts/InstrumentSans.ttf");
const BRICOLAGE: &[u8] = include_bytes!("../assets/fonts/BricolageGrotesque.ttf");
const PLEX_MONO: &[u8] = include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf");
const PLEX_MONO_MEDIUM: &[u8] = include_bytes!("../assets/fonts/IBMPlexMono-Medium.ttf");

/// The display font for headlines.
pub fn display() -> FontFamily {
    FontFamily::Name("display".into())
}

/// Monospace numbers, slightly heavier.
pub fn mono_medium() -> FontFamily {
    FontFamily::Name("mono-medium".into())
}

/// Loads the fonts and sets up both the light and dark styles.
pub fn install(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let add = |fonts: &mut egui::FontDefinitions, name: &str, bytes: &'static [u8]| {
        fonts.font_data.insert(
            name.to_string(),
            std::sync::Arc::new(egui::FontData::from_static(bytes)),
        );
    };
    add(&mut fonts, "instrument", INSTRUMENT_SANS);
    add(&mut fonts, "bricolage", BRICOLAGE);
    add(&mut fonts, "plex-mono", PLEX_MONO);
    add(&mut fonts, "plex-mono-medium", PLEX_MONO_MEDIUM);

    // Keep egui's own fonts as fallbacks for symbols like ▾ and ✕.
    let fallback_sans = fonts.families[&FontFamily::Proportional].clone();
    let fallback_mono = fonts.families[&FontFamily::Monospace].clone();
    let family = |first: &str, rest: &[String]| {
        let mut list = vec![first.to_string()];
        list.extend(rest.iter().cloned());
        list
    };
    fonts.families.insert(
        FontFamily::Proportional,
        family("instrument", &fallback_sans),
    );
    fonts
        .families
        .insert(FontFamily::Monospace, family("plex-mono", &fallback_mono));
    fonts
        .families
        .insert(display(), family("bricolage", &fallback_sans));
    fonts
        .families
        .insert(mono_medium(), family("plex-mono-medium", &fallback_mono));
    ctx.set_fonts(fonts);

    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let p = Palette::for_dark(theme == egui::Theme::Dark);
        ctx.style_mut_of(theme, |style| apply(style, &p));
    }
}

fn apply(style: &mut egui::Style, p: &Palette) {
    use FontFamily::{Monospace, Proportional};
    style.text_styles = [
        (TextStyle::Small, FontId::new(12.5, Proportional)),
        (TextStyle::Body, FontId::new(15.0, Proportional)),
        (TextStyle::Button, FontId::new(15.0, Proportional)),
        (TextStyle::Monospace, FontId::new(14.0, Monospace)),
        (TextStyle::Heading, FontId::new(30.0, display())),
    ]
    .into();

    let s = &mut style.spacing;
    s.item_spacing = egui::vec2(10.0, 8.0);
    s.button_padding = egui::vec2(14.0, 7.0);
    s.interact_size.y = 34.0;
    s.menu_margin = egui::Margin::same(8);
    // A scroll bar that takes its own space, so it never covers amounts.
    s.scroll = egui::style::ScrollStyle::solid();

    let v = &mut style.visuals;
    v.dark_mode = p.dark;
    v.override_text_color = Some(p.ink);
    v.weak_text_color = Some(p.muted);
    v.panel_fill = p.paper;
    v.window_fill = p.card;
    v.window_stroke = Stroke::new(1.0, p.rule);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(10);
    v.extreme_bg_color = p.card;
    v.text_edit_bg_color = Some(p.card);
    v.faint_bg_color = p.track;
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.warn;
    v.error_fg_color = p.over;
    v.selection.bg_fill = p.accent.gamma_multiply(0.25);
    v.selection.stroke = Stroke::new(1.0, p.accent);

    let radius = CornerRadius::same(8);
    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.rule);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.ink);
    w.noninteractive.bg_fill = p.card;
    for (state, fill, stroke) in [
        (&mut w.inactive, p.card, p.line),
        (&mut w.hovered, p.hover, p.muted),
        (&mut w.active, p.hover, p.ink),
        (&mut w.open, p.hover, p.line),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, stroke);
        state.fg_stroke = Stroke::new(1.0, p.ink);
        state.corner_radius = radius;
        state.expansion = 0.0;
    }
}

// ---------- colours ----------

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub paper: Color32,
    pub card: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub rule: Color32,
    pub line: Color32,
    pub track: Color32,
    pub hover: Color32,
    pub accent: Color32,
    pub over: Color32,
    pub warn: Color32,
    pub highlight: Color32,
    pub highlight_row: Color32,
}

impl Palette {
    pub fn for_dark(dark: bool) -> Self {
        if dark {
            Palette {
                dark,
                paper: hex(0x17_16_14),
                card: hex(0x21_20_1D),
                ink: hex(0xED_EA_E3),
                muted: hex(0xA3_9E_94),
                rule: hex(0x33_31_2C),
                line: hex(0x45_42_3C),
                track: hex(0x2E_2C_28),
                hover: hex(0x2A_28_24),
                accent: hex(0x74_C4_A2),
                over: hex(0xF0_8A_63),
                warn: hex(0xE8_C3_5A),
                highlight: hex(0x5A_4D_12),
                highlight_row: hex(0x2E_29_14),
            }
        } else {
            Palette {
                dark,
                paper: hex(0xFA_FA_F7),
                card: hex(0xFF_FF_FF),
                ink: hex(0x1C_1B_19),
                muted: hex(0x6B_67_60),
                rule: hex(0xE4_E1_DA),
                line: hex(0xD6_D2_C8),
                track: hex(0xEC_E9_E2),
                hover: hex(0xF3_F1_EC),
                accent: hex(0x1E_5B_47),
                over: hex(0xB5_44_1E),
                warn: hex(0x8A_5A_00),
                highlight: hex(0xFF_F0_A8),
                highlight_row: hex(0xFF_F8_D6),
            }
        }
    }

    pub fn of(ui: &egui::Ui) -> Self {
        Palette::for_dark(ui.visuals().dark_mode)
    }

    /// Pale background and readable text for a category's label.
    pub fn tint(&self, colour: Color32) -> (Color32, Color32) {
        if self.dark {
            (
                blend(self.card, colour, 0.28),
                blend(colour, Color32::WHITE, 0.45),
            )
        } else {
            (
                blend(Color32::WHITE, colour, 0.14),
                blend(colour, Color32::BLACK, 0.35),
            )
        }
    }
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

pub const UNSORTED: Color32 = hex(0xB8_B3_A9);

/// Each category's colour. Known ones are fixed; any new category you
/// make gets one from the spare list, always the same one for that name.
pub fn category_colour(category: &str) -> Color32 {
    match category {
        "Bills" => hex(0x3B_6E_A8),
        "Groceries" => hex(0x2F_8F_6B),
        "Shopping" => hex(0xD9_82_2B),
        "Food" => hex(0xC4_49_5B),
        "Transport" => hex(0x7A_5B_B5),
        "Subscriptions" => hex(0x2B_9B_A8),
        "Income" => hex(0x4E_7D_3A),
        crate::ledger::UNCATEGORISED => UNSORTED,
        other => {
            const SPARE: [Color32; 6] = [
                hex(0xB0_6A_3B),
                hex(0x5A_7D_9A),
                hex(0x9A_5B_8C),
                hex(0x6E_8B_3D),
                hex(0xA6_8A_2E),
                hex(0x4F_6D_7A),
            ];
            let sum: usize = other.bytes().map(|b| b as usize).sum();
            SPARE[sum % SPARE.len()]
        }
    }
}

// ---------- small pieces ----------

/// Bold display text for headings.
pub fn heading(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text)
        .family(display())
        .size(size)
        .variation("wght", 560.0)
}

/// Semi-bold body text.
pub fn bold(text: impl Into<String>) -> RichText {
    RichText::new(text).variation("wght", 600.0)
}

/// Money in monospace so the digits line up.
pub fn money(text: impl Into<String>) -> RichText {
    RichText::new(text)
        .family(egui::FontFamily::Monospace)
        .size(14.5)
}

/// A small coloured square for a category.
pub fn dot(ui: &mut egui::Ui, colour: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 3.0, colour);
}

/// A category name on a tinted pill. Returns the response so it can be
/// clicked.
pub fn chip(ui: &mut egui::Ui, category: &str) -> egui::Response {
    let p = Palette::of(ui);
    let (fill, text) = p.tint(category_colour(category));
    let label = if category == crate::ledger::UNCATEGORISED {
        "Not sorted"
    } else {
        category
    };
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.label(
                RichText::new(label)
                    .size(13.0)
                    .color(text)
                    .variation("wght", 520.0),
            )
        })
        .response
}

/// An uppercase section title with a heavy rule under it.
pub fn section_title(ui: &mut egui::Ui, title: &str, right: impl FnOnce(&mut egui::Ui)) {
    let p = Palette::of(ui);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title.to_uppercase())
                .size(12.5)
                .extra_letter_spacing(1.2)
                .variation("wght", 620.0),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
    });
    rule(ui, 2.0, p.ink);
}

/// A full-width horizontal line.
pub fn rule(ui: &mut egui::Ui, width: f32, colour: Color32) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), width),
        egui::Sense::hover(),
    );
    ui.painter().rect_filled(rect, 0.0, colour);
}

/// The dark "main action" button.
pub fn ink_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let p = Palette::of(ui);
    ui.add(
        egui::Button::new(RichText::new(text).color(p.paper).variation("wght", 560.0))
            .fill(p.ink)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(8)),
    )
}

/// A green button for the AI's "Ask".
pub fn accent_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    let p = Palette::of(ui);
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).color(p.paper).variation("wght", 600.0))
            .fill(p.accent)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(8)),
    )
}

/// A tinted pill button, used for suggested questions.
pub fn tinted_button(
    ui: &mut egui::Ui,
    text: &str,
    colour: Color32,
    enabled: bool,
) -> egui::Response {
    let p = Palette::of(ui);
    let (fill, ink) = p.tint(colour);
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).size(14.0).color(ink))
            .fill(fill)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(16)),
    )
}

/// A thin bar: `fraction` of it filled with `colour`.
pub fn bar(ui: &mut egui::Ui, width: f32, fraction: f32, colour: Color32) {
    let p = Palette::of(ui);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 8.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 4.0, p.track);
    let mut filled = rect;
    filled.set_width(rect.width() * fraction.clamp(0.0, 1.0));
    if filled.width() > 0.5 {
        ui.painter().rect_filled(filled, 4.0, colour);
    }
}

/// One bar split into coloured segments, one per (colour, share).
pub fn segmented_bar(ui: &mut egui::Ui, parts: &[(Color32, f32)]) {
    let total: f32 = parts.iter().map(|p| p.1).sum();
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 12.0), egui::Sense::hover());
    if total <= 0.0 {
        return;
    }
    let gap = 2.0;
    let usable = rect.width() - gap * (parts.len().saturating_sub(1)) as f32;
    let mut x = rect.left();
    for (colour, share) in parts {
        let w = usable * share / total;
        let seg = egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(w, 12.0));
        ui.painter().rect_filled(seg, 2.0, *colour);
        x += w + gap;
    }
}

/// A tinted box with a small label and a big number.
pub fn stat_box(ui: &mut egui::Ui, label: &str, value: &str, colour: Color32) {
    let p = Palette::of(ui);
    let (fill, ink) = p.tint(colour);
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(18, 12))
        .show(ui, |ui| {
            ui.set_min_width(150.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new(label).size(13.0).color(ink));
                ui.label(
                    RichText::new(value)
                        .family(mono_medium())
                        .size(20.0)
                        .color(p.ink),
                );
            });
        });
}

/// A white card with a thin border.
pub fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let p = Palette::of(ui);
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.rule))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::symmetric(26, 22))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        });
}
