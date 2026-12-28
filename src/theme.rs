//! Colours, fonts and the few widgets the whole program shares.

use eframe::egui::{self, Color32, CornerRadius, FontData, FontFamily, FontId, Response, Stroke, Ui, Vec2};

pub const ACCENT: Color32 = Color32::from_rgb(214, 104, 56);
pub const GREEN: Color32 = Color32::from_rgb(14, 177, 108);
pub const RED: Color32 = Color32::from_rgb(232, 84, 84);
pub const YELLOW: Color32 = Color32::from_rgb(214, 168, 40);
pub const BLUE: Color32 = Color32::from_rgb(38, 150, 200);
pub const PURPLE: Color32 = Color32::from_rgb(170, 110, 220);

/// The colors a tab can have, with their names.
pub fn tab_colors() -> [(Color32, &'static str); 8] {
    [
        (RED, tr!("Vermelho", "Red")),
        (Color32::from_rgb(240, 130, 40), tr!("Laranja", "Orange")),
        (YELLOW, tr!("Amarelo", "Yellow")),
        (GREEN, tr!("Verde", "Green")),
        (BLUE, tr!("Azul", "Blue")),
        (PURPLE, tr!("Roxo", "Purple")),
        (Color32::from_rgb(235, 105, 170), tr!("Rosa", "Pink")),
        (Color32::from_rgb(145, 145, 145), tr!("Cinza", "Gray")),
    ]
}

/// The font with the icons that prompts such as oh-my-posh, starship and powerlevel10k show.
pub const PROMPT_ICONS: &str = "prompt-icons";

pub fn fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    // The system's own interface font when it's where it usually is; the built-in one otherwise.
    let candidates = [
        "C:/Windows/Fonts/segoeui.ttf",
        "/System/Library/Fonts/SFNS.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/google-noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ];
    if let Some(bytes) = candidates.iter().find_map(|p| std::fs::read(p).ok()) {
        fonts.font_data.insert("system".into(), FontData::from_owned(bytes).into());
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "system".into());
    }
    // Apart from the others: some of them have other drawings under the same codes.
    let icons = FontData::from_static(include_bytes!("fonts/SymbolsNerdFontMono-Regular.ttf"));
    fonts.font_data.insert(PROMPT_ICONS.into(), icons.into());
    fonts.families.insert(FontFamily::Name(PROMPT_ICONS.into()), vec![PROMPT_ICONS.into()]);
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
}

pub fn apply(ctx: &egui::Context, dark: bool) {
    let theme = if dark { egui::Theme::Dark } else { egui::Theme::Light };
    ctx.set_theme(theme);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = Vec2::new(6.0, 5.0);
        s.spacing.button_padding = Vec2::new(9.0, 4.0);
        s.spacing.interact_size.y = 24.0;
        s.interaction.selectable_labels = false;
        for (style, size) in [
            (egui::TextStyle::Body, 13.0),
            (egui::TextStyle::Button, 13.0),
            (egui::TextStyle::Small, 11.0),
            (egui::TextStyle::Heading, 18.0),
        ] {
            s.text_styles.insert(style, FontId::proportional(size));
        }
        let v = &mut s.visuals;
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.corner_radius = CornerRadius::same(4);
            w.expansion = 0.0;
        }
        v.selection.bg_fill = ACCENT.gamma_multiply(0.45);
        v.selection.stroke = Stroke::new(1.0, if v.dark_mode { Color32::WHITE } else { Color32::BLACK });
        v.hyperlink_color = ACCENT;
        v.window_corner_radius = CornerRadius::same(8);
        if v.dark_mode {
            v.panel_fill = Color32::from_rgb(43, 43, 46);
            v.window_fill = Color32::from_rgb(48, 48, 52);
            v.extreme_bg_color = Color32::from_rgb(30, 30, 30);
            v.faint_bg_color = Color32::from_rgb(50, 50, 54);
            v.override_text_color = Some(Color32::from_rgb(222, 222, 226));
            v.widgets.inactive.weak_bg_fill = Color32::from_rgb(62, 62, 67);
            v.widgets.inactive.bg_fill = Color32::from_rgb(88, 88, 95); // check boxes, sliders
            v.widgets.hovered.weak_bg_fill = Color32::from_rgb(76, 76, 82);
            v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(64, 64, 68));
        } else {
            v.widgets.inactive.bg_fill = Color32::from_rgb(196, 197, 202);
            v.panel_fill = Color32::from_rgb(240, 240, 242);
            v.window_fill = Color32::from_rgb(250, 250, 251);
            v.extreme_bg_color = Color32::WHITE;
            v.faint_bg_color = Color32::from_rgb(230, 231, 234);
            v.override_text_color = Some(Color32::from_rgb(36, 36, 40));
        }
    });
}

pub fn weak(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode { Color32::from_gray(150) } else { Color32::from_gray(105) }
}

/// The toolbar's icon-over-label button, 50 points wide like the original's.
pub fn ribbon_button(ui: &mut Ui, icon: &str, label: &str, tint: Color32, on: bool, tip: &str) -> Response {
    let font = FontId::proportional(11.0);
    let text = ui.painter().layout_no_wrap(label.to_owned(), font, ui.visuals().text_color());
    let size = Vec2::new((text.size().x + 10.0).max(50.0), 50.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    let fill = if response.is_pointer_button_down_on() {
        ui.visuals().widgets.active.weak_bg_fill
    } else if response.hovered() || response.has_focus() {
        ui.visuals().widgets.hovered.weak_bg_fill
    } else if on {
        ACCENT.gamma_multiply(0.35)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 5.0, fill);
    let fade = if ui.is_enabled() { 1.0 } else { 0.4 };
    let icon_at = egui::pos2(rect.center().x, rect.top() + 18.0);
    let icon_font = FontId::proportional(25.0);
    ui.painter().text(icon_at, egui::Align2::CENTER_CENTER, icon, icon_font, tint.gamma_multiply(fade));
    let at = egui::pos2(rect.center().x - text.size().x / 2.0, rect.bottom() - text.size().y - 2.0);
    ui.painter().galley(at, text, ui.visuals().text_color());
    response.on_hover_text(tip)
}

/// A small icon-only button.
pub fn icon_button(ui: &mut Ui, icon: &str, tint: Option<Color32>, tip: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(23.0, 23.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), tip));
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let mut color = tint.unwrap_or(ui.visuals().text_color());
    if !ui.is_enabled() {
        color = color.gamma_multiply(0.4);
    }
    let font = FontId::proportional(16.0);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, icon, font, color);
    response.on_hover_text(tip)
}

/// The main button of a dialog.
pub fn primary(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let text = egui::RichText::new(label).color(Color32::WHITE);
    ui.add_enabled(enabled, egui::Button::new(text).fill(ACCENT).min_size(Vec2::new(90.0, 28.0)))
}

pub fn secondary(ui: &mut Ui, label: &str) -> Response {
    ui.add(egui::Button::new(label).min_size(Vec2::new(80.0, 28.0)))
}

pub fn bytes(n: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    let digits = if i == 0 || v >= 100.0 { 0 } else { 1 };
    let text = format!("{v:.digits$} {}", units[i]);
    // Decimal comma in Portuguese, decimal point in English.
    if crate::i18n::is_en() { text } else { text.replace('.', ",") }
}

pub fn date(secs: u32) -> String {
    chrono::DateTime::from_timestamp(secs as i64, 0)
        .map(|t| {
            let pattern = if crate::i18n::is_en() { "%m/%d/%Y %H:%M" } else { "%d/%m/%Y %H:%M" };
            t.with_timezone(&chrono::Local).format(pattern).to_string()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn sizes() {
        assert_eq!(super::bytes(0), "0 B");
        assert_eq!(super::bytes(1536), "1,5 KB");
        assert_eq!(super::bytes(500 * 1024 * 1024), "500 MB");
        crate::i18n::with_lang(crate::i18n::Lang::En, || {
            assert_eq!(super::bytes(0), "0 B");
            assert_eq!(super::bytes(1536), "1.5 KB");
            assert_eq!(super::bytes(500 * 1024 * 1024), "500 MB");
        });
    }

    #[test]
    fn dates_follow_the_language() {
        use chrono::TimeZone;
        let t = chrono::Local.with_ymd_and_hms(2024, 3, 9, 14, 5, 0).unwrap().timestamp() as u32;
        crate::i18n::with_lang(crate::i18n::Lang::Pt, || assert_eq!(super::date(t), "09/03/2024 14:05"));
        crate::i18n::with_lang(crate::i18n::Lang::En, || assert_eq!(super::date(t), "03/09/2024 14:05"));
    }
}
