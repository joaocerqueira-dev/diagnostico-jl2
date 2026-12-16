//! Asset label: JL2 logo | QR code. The QR opens the same technical-sheet PDF "Salvar PDF" makes,
//! published in the connected Google Drive / OneDrive.
use super::{Section, tema};
use eframe::egui;
use image::{Rgba, RgbaImage};
use std::sync::{Arc, Mutex};

/// Label height in pixels; the label is 3× as wide (the template's proportion), sharp enough to print.
const H: u32 = 600;

/// Draws the label: logo, a thin divider and the QR code on white, like the JL2 template.
pub fn render(text: &str) -> Result<RgbaImage, String> {
    let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M).map_err(|e| format!("Não foi possível gerar o QR code: {e}"))?;
    let (w, h) = (H * 3, H);
    let mut img = RgbaImage::from_pixel(w, h, Rgba([255, 255, 255, 255]));
    let black = Rgba([0, 0, 0, 255]);

    // Logo: only the "JL2" mark (the artwork's first 436 px; "SOLUTIONS" and the glow are left out),
    // inked solid black where the white artwork is opaque, cropped to its edges.
    let art = image::load_from_memory(include_bytes!("../assets/logo.png")).map_err(|e| e.to_string())?.to_rgba8();
    let ink = |x: u32, y: u32| art.get_pixel(x, y)[3] > 160;
    let pts: Vec<(u32, u32)> = (0..art.height()).flat_map(|y| (0..436.min(art.width())).map(move |x| (x, y))).filter(|&(x, y)| ink(x, y)).collect();
    let (x0, x1) = (pts.iter().map(|p| p.0).min().unwrap_or(0), pts.iter().map(|p| p.0).max().unwrap_or(1));
    let (y0, y1) = (pts.iter().map(|p| p.1).min().unwrap_or(0), pts.iter().map(|p| p.1).max().unwrap_or(1));
    let mark = image::imageops::crop_imm(&art, x0, y0, x1 - x0 + 1, y1 - y0 + 1).to_image();
    let lw = H * 27 / 20;
    let lh = lw * mark.height() / mark.width();
    let mark = image::imageops::resize(&mark, lw, lh, image::imageops::FilterType::Lanczos3);
    let (lx, ly) = (H * 3 / 20, (h - lh) / 2);
    for (x, y, p) in mark.enumerate_pixels() {
        // Smooth edges, but faint glow (low alpha) stays white.
        let a = (p[3] as i32 - 96).clamp(0, 128) * 255 / 128;
        if a > 0 {
            let v = (255 - a) as u8;
            img.put_pixel(lx + x, ly + y, Rgba([v, v, v, 255]));
        }
    }

    // Divider.
    let dx = H * 7 / 4;
    for x in dx..dx + (H / 80).max(2) {
        for y in h / 4..h * 3 / 4 {
            img.put_pixel(x, y, black);
        }
    }

    // QR code, whole pixels per module so it prints crisp.
    let n = code.width() as u32;
    let m = (H * 4 / 5) / n;
    let side = m * n;
    let (qx, qy) = (H * 39 / 20 + (H * 4 / 5 - side) / 2, (h - side) / 2);
    for (i, c) in code.to_colors().into_iter().enumerate() {
        if c == qrcode::Color::Dark {
            let (cx, cy) = (i as u32 % n, i as u32 / n);
            for y in 0..m {
                for x in 0..m {
                    img.put_pixel(qx + cx * m + x, qy + cy * m + y, black);
                }
            }
        }
    }
    Ok(img)
}

type Made = Result<(String, RgbaImage), String>;

/// The label window: the PDF goes up first, then the label with its link is shown and can be saved.
pub struct Etiqueta {
    pending: Option<Arc<Mutex<Option<Made>>>>,
    made: Option<Made>,
    tex: Option<egui::TextureHandle>,
    pub msg: Option<Result<String, String>>,
}

impl Etiqueta {
    pub fn new(s: &[Section], when: &str, ctx: &egui::Context) -> Self {
        let host = super::host_name().to_string();
        // Byte for byte what "Salvar PDF" writes for this analysis.
        let bytes = super::pdf::build(s, &super::highlights(s), when, &host);
        let safe: String = host.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '.' { c } else { '_' }).collect();
        let stamp: String = when.chars().map(|c| if c.is_ascii_digit() { c } else { '-' }).collect::<String>().split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
        let name = format!("Ficha tecnica - {safe} - {stamp}.pdf");
        let slot = Arc::new(Mutex::new(None));
        let (out, ctx) = (slot.clone(), ctx.clone());
        std::thread::spawn(move || {
            let made = std::panic::catch_unwind(|| super::backup::publish_pdf(&bytes, &name).and_then(|url| Ok((url.clone(), render(&url)?)))).unwrap_or(Err("Erro interno ao gerar a etiqueta.".into()));
            *super::usb::lk(&out) = Some(made);
            ctx.request_repaint();
        });
        Self { pending: Some(slot), made: None, tex: None, msg: None }
    }

    /// Returns false when the window is closed.
    pub fn ui(&mut self, ctx: &egui::Context) -> bool {
        let p = tema::c();
        let mut open = true;
        if let Some(made) = self.pending.as_ref().and_then(|s| super::usb::lk(s).take()) {
            self.made = Some(made);
            self.pending = None;
        }
        egui::Modal::new(egui::Id::unique("etiqueta-qr")).frame(tema::card(false).inner_margin(24)).show(ctx, |ui| {
            ui.set_width(640.0);
            ui.label(egui::RichText::new("Etiqueta com QR code").size(20.0).family(tema::bold()));
            ui.label(egui::RichText::new("Ao escanear com a câmera do celular, abre o PDF da ficha técnica deste computador.").color(p.muted));
            ui.add_space(12.0);
            let mut save = false;
            match &self.made {
                None => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().color(p.accent));
                        ui.label("Enviando o PDF para a nuvem e criando o link...");
                    });
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
                }
                Some(Err(e)) => {
                    ui.add(egui::Label::new(egui::RichText::new(e).color(p.danger)).wrap());
                }
                Some(Ok((url, img))) => {
                    let tex = self.tex.get_or_insert_with(|| {
                        let size = [img.width() as usize, img.height() as usize];
                        ctx.load_texture("etiqueta", egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()), egui::TextureOptions::LINEAR)
                    });
                    egui::Frame::new().stroke(egui::Stroke::new(1.0, p.border)).corner_radius(tema::R_SM).show(ui, |ui| {
                        ui.add(egui::Image::new((tex.id(), egui::vec2(636.0, 212.0))));
                    });
                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new("Link do PDF:").color(p.muted));
                        ui.hyperlink_to(egui::RichText::new(url).size(12.5), url);
                    });
                    save = true;
                }
            }
            if let Some(m) = &self.msg {
                let (t, c) = match m {
                    Ok(t) => (t, p.success),
                    Err(t) => (t, p.danger),
                };
                ui.add_space(8.0);
                tema::badge(ui, t, c);
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if save && ui.add(tema::primary("save", "Salvar etiqueta (PNG)")).clicked() {
                    self.msg = self.save();
                }
                if ui.add(tema::ghost("close", "Fechar")).clicked() {
                    open = false;
                }
            });
        });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            open = false;
        }
        open
    }

    fn save(&self) -> Option<Result<String, String>> {
        let Some(Ok((_, img))) = &self.made else { return None };
        let name = super::host_name().chars().filter(|c| c.is_alphanumeric() || *c == '-' || *c == ' ').collect::<String>();
        let mut d = rfd::FileDialog::new().set_title("Salvar etiqueta").set_file_name(format!("Etiqueta - {}.png", name.trim())).add_filter("Imagem PNG", &["png"]);
        if let Some(desk) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).ok().map(|h| std::path::Path::new(&h).join("Desktop")).filter(|p| p.is_dir()) {
            d = d.set_directory(desk);
        }
        let mut path = d.save_file()?;
        if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) {
            path.set_extension("png");
        }
        Some(img.save(&path).map(|()| format!("Etiqueta salva em {}", path.display())).map_err(|e| format!("Não foi possível salvar a etiqueta: {e}")))
    }
}

#[test]
fn label_renders_and_fits() {
    let img = render("https://drive.google.com/open?id=1AbCdEfGhIjKlMnOpQrStUvWxYz0123456").unwrap();
    if let Ok(out) = std::env::var("JL2_LABEL_OUT") {
        img.save(out).unwrap();
    }
    assert_eq!((img.width(), img.height()), (H * 3, H));
    // A long OneDrive link still fits the QR area.
    assert!(render(&format!("https://1drv.ms/b/c/{}", "x".repeat(300))).is_ok());
}
