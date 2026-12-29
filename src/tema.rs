//! JL2 Solutions design system: semantic colour tokens (dark and light), Space Grotesk type,
//! radius/spacing scale and the shared components (buttons, status badges, cards, chips, stepper).
use super::Section;
use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Frame, Margin, RichText, Shadow, Stroke, Ui};
use std::sync::atomic::{AtomicBool, Ordering};

/// Semantic tokens (cor/*). Components only use these, so the theme swaps by itself.
pub struct Pal {
    pub bg: Color32,
    pub surface: Color32,
    pub surface2: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub accent_text: Color32,
    pub on_accent: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
}

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub const DARK: Pal = Pal {
    bg: hex(0x020617),
    surface: hex(0x0F172A),
    surface2: hex(0x1E293B),
    border: hex(0x334155),
    text: hex(0xE2E8F0),
    muted: hex(0x94A3B8),
    accent: hex(0x06B6D4),
    accent_text: hex(0x22D3EE),
    on_accent: hex(0x020617),
    success: hex(0x22C55E),
    warning: hex(0xF59E0B),
    danger: hex(0xEF4444),
};

pub const LIGHT: Pal = Pal {
    bg: hex(0xF8FAFC),
    surface: hex(0xFFFFFF),
    surface2: hex(0xF1F5F9),
    border: hex(0xE2E8F0),
    text: hex(0x020617),
    muted: hex(0x475569),
    accent: hex(0x0E7490),
    accent_text: hex(0x0E7490),
    on_accent: hex(0xFFFFFF),
    success: hex(0x15803D),
    warning: hex(0xB45309),
    danger: hex(0xB91C1C),
};

static IS_LIGHT: AtomicBool = AtomicBool::new(false);

/// The active palette.
pub fn c() -> &'static Pal {
    if IS_LIGHT.load(Ordering::Relaxed) { &LIGHT } else { &DARK }
}

pub fn is_light() -> bool {
    IS_LIGHT.load(Ordering::Relaxed)
}

// Radius scale (raio/sm, md, lg, pill).
pub const R_SM: u8 = 8;
pub const R_MD: u8 = 12;
pub const R_LG: u8 = 16;
pub const R_PILL: u8 = 99;

pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}
pub fn semi() -> FontFamily {
    FontFamily::Name("semi".into())
}

/// Loads Space Grotesk (OFL) and applies the palette.
pub fn apply(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    for (name, bytes) in [
        ("sg-regular", &include_bytes!("../assets/fonts/SpaceGrotesk-Regular.ttf")[..]),
        ("sg-medium", &include_bytes!("../assets/fonts/SpaceGrotesk-Medium.ttf")[..]),
        ("sg-bold", &include_bytes!("../assets/fonts/SpaceGrotesk-Bold.ttf")[..]),
    ] {
        fonts.font_data.insert(name.into(), std::sync::Arc::new(egui::FontData::from_static(bytes)));
    }
    let with = |first: &str| std::iter::once(first.to_string()).chain(fallback.iter().cloned()).collect::<Vec<_>>();
    fonts.families.insert(FontFamily::Proportional, with("sg-regular"));
    fonts.families.insert(semi(), with("sg-medium"));
    fonts.families.insert(bold(), with("sg-bold"));
    ctx.set_fonts(fonts);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(12.0, 8.0);
        s.spacing.button_padding = egui::vec2(16.0, 9.0);
        use egui::TextStyle::*;
        s.text_styles = [
            (Heading, FontId::new(24.0, bold())),
            (Body, FontId::proportional(15.0)),
            (Button, FontId::new(15.0, semi())),
            (Small, FontId::proportional(12.0)),
            (Monospace, FontId::monospace(13.0)),
        ]
        .into();
    });
    set_light(ctx, false);
}

/// Switches between the dark and light themes.
pub fn set_light(ctx: &egui::Context, light: bool) {
    IS_LIGHT.store(light, Ordering::Relaxed);
    let p = c();
    let mut v = if light { egui::Visuals::light() } else { egui::Visuals::dark() };
    v.panel_fill = p.bg;
    v.window_fill = p.surface;
    v.extreme_bg_color = p.surface2;
    v.faint_bg_color = p.surface2;
    v.override_text_color = Some(p.text);
    v.hyperlink_color = p.accent_text;
    v.selection.bg_fill = p.accent.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0, p.accent);
    for (w, fill, stroke) in [
        (&mut v.widgets.noninteractive, p.surface, p.border),
        (&mut v.widgets.inactive, p.surface2, p.border),
        (&mut v.widgets.hovered, p.surface2, p.accent),
        (&mut v.widgets.active, p.accent, p.accent),
        (&mut v.widgets.open, p.surface2, p.border),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::new(1.0, stroke);
        w.corner_radius = CornerRadius::same(R_MD);
        w.fg_stroke.color = p.text;
    }
    // Otherwise egui follows the theme of Windows, whose style wouldn't have these colours.
    ctx.set_theme(if light { egui::Theme::Light } else { egui::Theme::Dark });
    ctx.set_visuals(v);
}

/// Card surface (raio/lg). `glow` gives the cyan shine used for highlighted cards in dark mode.
pub fn card(glow: bool) -> Frame {
    let p = c();
    let shadow = if is_light() {
        Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(18) }
    } else if glow {
        Shadow { offset: [0, 0], blur: 22, spread: 0, color: p.accent.gamma_multiply(0.18) }
    } else {
        Shadow::NONE
    };
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, if glow && !is_light() { p.accent.gamma_multiply(0.45) } else { p.border }))
        .corner_radius(R_LG)
        .inner_margin(20)
        .shadow(shadow)
}

pub fn card_frame() -> Frame {
    card(false)
}

/// Status colour for a verdict word at the start of a value ("Boa", "Atenção - ...", "Ruim").
pub fn status_color(v: &str) -> Option<Color32> {
    let p = c();
    match v.split([' ', '-']).next().unwrap_or("") {
        "Boa" | "Normal" | "Saudável" | "Ativado" | "Concluído" => Some(p.success),
        "Atenção" | "Alerta" => Some(p.warning),
        "Ruim" | "Crítica" => Some(p.danger),
        "Não" => Some(p.muted),
        _ => None,
    }
}

/// Status badge: outlined pill with a dot, like "● Em andamento".
pub fn badge(ui: &mut Ui, text: &str, color: Color32) {
    Frame::new()
        .fill(color.gamma_multiply(0.08))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.8)))
        .corner_radius(R_PILL)
        .inner_margin(Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(6.0, 6.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 3.0, color);
                ui.label(RichText::new(text).color(color).family(semi()).size(12.5).extra_letter_spacing(0.3));
            });
        });
}

/// Neutral chip (feature lists).
pub fn chip(ui: &mut Ui, text: &str) {
    let p = c();
    let text = RichText::new(text).color(p.muted).size(13.0);
    // A frame doesn't go to the next line by itself: its width is only known after it is drawn. 30: margins and border.
    let width = egui::WidgetText::from(text.clone()).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Body).size().x + 30.0;
    if width > ui.available_size_before_wrap().x {
        ui.end_row();
    }
    Frame::new().fill(p.surface2).stroke(Stroke::new(1.0, p.border)).corner_radius(R_PILL).inner_margin(Margin::symmetric(14, 6)).show(ui, |ui| {
        ui.add(egui::Label::new(text).extend());
    });
}

/// Selectable pill (Remoto / Presencial style): cyan when chosen.
pub fn choice(ui: &mut Ui, selected: bool, text: &str) -> bool {
    let p = c();
    let (fill, fg) = if selected { (p.accent, p.on_accent) } else { (p.surface2, p.text) };
    ui.add(egui::Button::new(RichText::new(text).color(fg).family(semi()).size(14.0)).fill(fill).stroke(Stroke::new(1.0, if selected { p.accent } else { p.border })).corner_radius(R_PILL))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// Section label: cyan caps with letter spacing and a hairline, like "CORES · MARCA ———".
pub fn label(ui: &mut Ui, text: &str) {
    let p = c();
    ui.horizontal(|ui| {
        ui.label(RichText::new(text.to_uppercase()).color(p.accent_text).family(semi()).size(12.0).extra_letter_spacing(1.2));
        let y = ui.min_rect().center().y;
        let x0 = ui.cursor().left() + 4.0;
        let x1 = ui.max_rect().right();
        ui.painter().hline(x0..=x1, y, Stroke::new(1.0, p.border));
    });
    ui.add_space(10.0);
}

/// Coolicons (MIT, Kryston Schwarze), line/regular style, recoloured white so tint gives any colour.
pub fn src(name: &str) -> egui::ImageSource<'static> {
    match name {
        "desktop-tower" => egui::include_image!("../assets/icons/desktop-tower.svg"),
        "clipboard-list" => egui::include_image!("../assets/icons/clipboard-list.svg"),
        "hard-drive" => egui::include_image!("../assets/icons/hard-drive.svg"),
        "gauge" => egui::include_image!("../assets/icons/gauge.svg"),
        "desktop" => egui::include_image!("../assets/icons/desktop.svg"),
        "window" => egui::include_image!("../assets/icons/window.svg"),
        "cpu" => egui::include_image!("../assets/icons/cpu.svg"),
        "layers" => egui::include_image!("../assets/icons/layers.svg"),
        "grid" => egui::include_image!("../assets/icons/grid.svg"),
        "folder" => egui::include_image!("../assets/icons/folder.svg"),
        "shield-check" => egui::include_image!("../assets/icons/shield-check.svg"),
        "monitor" => egui::include_image!("../assets/icons/monitor.svg"),
        "wifi-high" => egui::include_image!("../assets/icons/wifi-high.svg"),
        "chart-line" => egui::include_image!("../assets/icons/chart-line.svg"),
        "thermometer" => egui::include_image!("../assets/icons/thermometer.svg"),
        "flame" => egui::include_image!("../assets/icons/flame.svg"),
        "trophy" => egui::include_image!("../assets/icons/trophy.svg"),
        "rotate-right" => egui::include_image!("../assets/icons/rotate-right.svg"),
        "save" => egui::include_image!("../assets/icons/save.svg"),
        "copy" => egui::include_image!("../assets/icons/copy.svg"),
        "play" => egui::include_image!("../assets/icons/play.svg"),
        "stop" => egui::include_image!("../assets/icons/stop.svg"),
        "download" => egui::include_image!("../assets/icons/download.svg"),
        "triangle-warning" => egui::include_image!("../assets/icons/triangle-warning.svg"),
        "circle-check" => egui::include_image!("../assets/icons/circle-check.svg"),
        "moon" => egui::include_image!("../assets/icons/moon.svg"),
        "sun" => egui::include_image!("../assets/icons/sun.svg"),
        "settings-sparkle" => egui::include_image!("../assets/icons/settings-sparkle.svg"),
        "usb" => egui::include_image!("../assets/icons/usb.svg"),
        "cloud-download" => egui::include_image!("../assets/icons/cloud-download.svg"),
        "external-link" => egui::include_image!("../assets/icons/external-link.svg"),
        "folder-open" => egui::include_image!("../assets/icons/folder-open.svg"),
        "archive" => egui::include_image!("../assets/icons/archive.svg"),
        "cloud-upload" => egui::include_image!("../assets/icons/cloud-upload.svg"),
        "folder-plus" => egui::include_image!("../assets/icons/folder-plus.svg"),
        "close" => egui::include_image!("../assets/icons/close.svg"),
        "cloud-check" => egui::include_image!("../assets/icons/cloud-check.svg"),
        "database-backup-corner" => egui::include_image!("../assets/icons/database-backup-corner.svg"),
        _ => egui::include_image!("../assets/icons/info.svg"),
    }
}

/// An icon image tinted with `color`, `size` points square.
pub fn img(name: &str, color: Color32, size: f32) -> egui::Image<'static> {
    egui::Image::new(src(name)).tint(color).fit_to_exact_size(egui::vec2(size, size))
}

/// Icon tile: rounded square on surface-2 with a hairline border and a cyan (or given) icon.
pub fn icon(ui: &mut Ui, name: &str, color: Color32, size: f32) {
    let p = c();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    ui.painter().rect_filled(rect, R_MD as f32 * size / 40.0, p.surface2);
    ui.painter().rect_stroke(rect, R_MD as f32 * size / 40.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
    let inner = egui::Rect::from_center_size(rect.center(), egui::vec2(size * 0.52, size * 0.52));
    img(name, color, size * 0.52).paint_at(ui, inner);
}

/// An inline icon in a row of text.
pub fn inline(ui: &mut Ui, name: &str, color: Color32) {
    ui.add(img(name, color, 18.0));
}

pub fn icon_for(title: &str) -> &'static str {
    let t = title.to_lowercase();
    match () {
        _ if t.starts_with("sistema") => "desktop",
        _ if t.starts_with("windows") => "window",
        _ if t.starts_with("processador") => "cpu",
        _ if t.starts_with("memória") => "layers",
        _ if t.starts_with("placa-mãe") => "grid",
        _ if t.starts_with("disco") => "hard-drive",
        _ if t.starts_with("verificação") => "shield-check",
        _ if t.starts_with("partições") => "folder",
        _ if t.starts_with("placa de vídeo") => "monitor",
        _ if t.starts_with("rede") => "wifi-high",
        _ if t.starts_with("resultado") => "chart-line",
        _ => "info",
    }
}

/// A titled card with key/value rows; verdict values become status badges.
pub fn section_card(ui: &mut Ui, sec: &Section, id: usize) {
    let p = c();
    // A disk whose verdict isn't good gets the highlighted border.
    let verdict = sec.i.iter().find(|i| i.k == "Situação").and_then(|i| status_color(&i.v));
    card(false)
        .stroke(Stroke::new(1.0, verdict.filter(|v| *v != p.success && *v != p.muted).map(|v| v.gamma_multiply(0.7)).unwrap_or(p.border)))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                icon(ui, icon_for(&sec.t), p.accent_text, 38.0);
                ui.add_space(2.0);
                ui.label(RichText::new(&sec.t).size(17.0).family(semi()).color(p.text));
            });
            ui.add_space(12.0);
            egui::Grid::new(("g", id)).num_columns(2).spacing([20.0, 10.0]).min_col_width(130.0).show(ui, |ui| {
                for it in &sec.i {
                    ui.label(RichText::new(&it.k).color(p.muted).size(14.0));
                    match status_color(&it.v) {
                        Some(col) if it.v.chars().count() <= 16 => badge(ui, &it.v, col),
                        Some(col) => {
                            ui.add(egui::Label::new(RichText::new(&it.v).color(col).family(semi()).size(14.0)).wrap());
                        }
                        None => {
                            ui.add(egui::Label::new(RichText::new(&it.v).color(p.text).family(semi()).size(14.0)).wrap());
                        }
                    }
                    ui.end_row();
                }
            });
        });
    ui.add_space(16.0);
}

/// Highlight tile (cyan glow): icon, caps label, big value, optional detail line.
pub fn tile(ui: &mut Ui, glyph: &str, label_text: &str, value: &str, sub: &str, width: f32) {
    let p = c();
    card(true).inner_margin(18).show(ui, |ui| {
        ui.set_width(width - 38.0);
        ui.set_min_height(96.0);
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                icon(ui, glyph, p.accent_text, 32.0);
                ui.label(RichText::new(label_text.to_uppercase()).size(11.5).color(p.muted).family(semi()).extra_letter_spacing(1.0));
            });
            ui.add_space(8.0);
            ui.add(egui::Label::new(RichText::new(value).size(21.0).family(bold()).color(p.text)).truncate());
            if !sub.is_empty() {
                ui.add(egui::Label::new(RichText::new(sub).size(12.5).color(p.muted)).truncate());
            }
        });
    });
}

/// Page title (H1) and subtitle on the left, actions (right to left) on the right.
pub fn page_header(ui: &mut Ui, title: &str, subtitle: &str, actions: impl FnOnce(&mut Ui)) {
    let p = c();
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new("JL2 SOLUTIONS · DIAGNÓSTICO").size(11.5).color(p.accent_text).family(semi()).extra_letter_spacing(1.2));
            ui.add_space(2.0);
            ui.label(RichText::new(title).size(28.0).family(bold()).color(p.text));
            ui.label(RichText::new(subtitle).size(14.0).color(p.muted));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), actions);
    });
    ui.add_space(22.0);
}

/// Primary button: cyan fill, dark text.
pub fn primary<'a>(icon: &str, text: &'a str) -> egui::Button<'a> {
    let p = c();
    egui::Button::image_and_text(img(icon, p.on_accent, 16.0), RichText::new(text).family(semi()).color(p.on_accent))
        .fill(p.accent)
        .stroke(Stroke::NONE)
        .corner_radius(R_MD)
}

/// Secondary button: cyan outline, cyan text.
pub fn secondary<'a>(icon: &str, text: &'a str) -> egui::Button<'a> {
    let p = c();
    egui::Button::image_and_text(img(icon, p.accent_text, 16.0), RichText::new(text).family(semi()).color(p.accent_text))
        .fill(p.accent.gamma_multiply(0.06))
        .stroke(Stroke::new(1.0, p.accent))
        .corner_radius(R_MD)
}

/// Ghost button: no fill, cyan text.
pub fn ghost<'a>(icon: &str, text: &'a str) -> egui::Button<'a> {
    let p = c();
    egui::Button::image_and_text(img(icon, p.accent_text, 16.0), RichText::new(text).family(semi()).color(p.accent_text))
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .corner_radius(R_MD)
}

/// Destructive button: red fill.
pub fn danger<'a>(icon: &str, text: &'a str) -> egui::Button<'a> {
    let p = c();
    egui::Button::image_and_text(img(icon, Color32::WHITE, 16.0), RichText::new(text).family(semi()).color(Color32::WHITE))
        .fill(p.danger)
        .stroke(Stroke::NONE)
        .corner_radius(R_MD)
}

/// Progress stepper (Aberto → Orçamento → Execução → Concluído): `current` is the active step.
pub fn stepper(ui: &mut Ui, steps: &[&str], current: usize) {
    let p = c();
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 42.0), egui::Sense::hover());
    let n = steps.len().max(2);
    let x = |i: usize| rect.left() + 10.0 + (rect.width() - 20.0) * i as f32 / (n - 1) as f32;
    let y = rect.top() + 10.0;
    let paint = ui.painter();
    paint.hline(x(0)..=x(n - 1), y, Stroke::new(2.0, p.border));
    paint.hline(x(0)..=x(current.min(n - 1)), y, Stroke::new(2.0, p.accent));
    for (i, s) in steps.iter().enumerate() {
        let done = i <= current;
        if i == current {
            paint.circle_filled(egui::pos2(x(i), y), 8.0, p.accent.gamma_multiply(0.25));
        }
        paint.circle_filled(egui::pos2(x(i), y), 5.0, if done { p.accent } else { p.surface2 });
        paint.circle_stroke(egui::pos2(x(i), y), 5.0, Stroke::new(1.5, if done { p.accent } else { p.border }));
        let align = if i == 0 { egui::Align2::LEFT_TOP } else if i == n - 1 { egui::Align2::RIGHT_TOP } else { egui::Align2::CENTER_TOP };
        let tx = if i == 0 { x(i) - 6.0 } else if i == n - 1 { x(i) + 6.0 } else { x(i) };
        let col = if i == current { p.accent_text } else if done { p.text } else { p.muted };
        paint.text(egui::pos2(tx, y + 14.0), align, *s, FontId::new(12.5, semi()), col);
    }
}

/// Skeleton placeholder card shown while data loads.
pub fn skeleton(ui: &mut Ui, rows: usize) {
    let p = c();
    let t = ui.input(|i| i.time) as f32;
    let shade = p.surface2.lerp_to_gamma(p.border, 0.5 + 0.5 * (t * 2.5).sin());
    card(false).show(ui, |ui| {
        ui.set_width(ui.available_width());
        for (i, w) in [0.35, 0.8, 0.6, 0.7, 0.5, 0.65].iter().take(rows).enumerate() {
            let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width() * w, if i == 0 { 14.0 } else { 10.0 }), egui::Sense::hover());
            ui.painter().rect_filled(r, R_SM as f32 / 2.0, shade);
            ui.add_space(if i == 0 { 12.0 } else { 6.0 });
        }
    });
    // ~30 fps is plenty for the pulse; a continuous repaint kept the CPU busy while loading.
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
    ui.add_space(16.0);
}

/// Sidebar navigation entry (tab-bar style): cyan icon and label when active.
pub fn nav_item(ui: &mut Ui, glyph: &str, label_text: &str, selected: bool) -> bool {
    let p = c();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 44.0), egui::Sense::click());
    let paint = ui.painter();
    if selected {
        paint.rect_filled(rect, R_MD as f32, p.accent.gamma_multiply(0.12));
        paint.rect_stroke(rect, R_MD as f32, Stroke::new(1.0, p.accent.gamma_multiply(0.5)), egui::StrokeKind::Inside);
    } else if resp.hovered() {
        paint.rect_filled(rect, R_MD as f32, p.surface2);
    }
    let col = if selected { p.accent_text } else { p.muted };
    let ir = egui::Rect::from_center_size(rect.left_center() + egui::vec2(26.0, 0.0), egui::vec2(20.0, 20.0));
    img(glyph, col, 20.0).paint_at(ui, ir);
    paint.text(rect.left_center() + egui::vec2(46.0, 0.0), egui::Align2::LEFT_CENTER, label_text, FontId::new(15.0, if selected { semi() } else { FontFamily::Proportional }), if selected { p.text } else { p.muted });
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}
