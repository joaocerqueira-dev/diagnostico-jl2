#![windows_subsystem = "windows"]

use eframe::egui;
use serde::Deserialize;
use std::sync::mpsc::{Receiver, channel};

mod otimizar;
mod pdf;
mod saude;
mod tema;
mod teste;
mod usb;
mod backup;
mod etiqueta;

#[derive(Deserialize, Clone)]
struct Item {
    k: String,
    v: String,
}

#[derive(Deserialize, Clone)]
struct Section {
    t: String,
    i: Vec<Item>,
}

fn kv(k: &str, v: impl ToString) -> Item {
    Item { k: k.into(), v: v.to_string() }
}

fn ghz(f: u64) -> String {
    // ponytail: unit differs between sysinfo platforms (MHz vs kHz); scale down until it looks like GHz.
    let mut g = f as f64;
    while g > 100.0 {
        g /= 1000.0;
    }
    format!("{g:.2} GHz")
}

fn gb(b: u64) -> String {
    format!("{:.1} GB", b as f64 / 1_073_741_824.0)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn b64(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// Builds a hidden PowerShell process running `script` (Windows only).
#[cfg(windows)]
fn ps_command(script: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    let utf16: Vec<u8> = script.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
    let mut cmd = std::process::Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &b64(&utf16)])
        .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd
}

#[cfg(windows)]
fn run_ps(script: &str) -> Option<String> {
    let out = ps_command(script).output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Windows: one PowerShell/WMI pass gives the full sheet.
#[cfg(windows)]
fn collect_windows() -> Option<Vec<Section>> {
    let text = run_ps(include_str!("coletar.ps1"))?;
    let json = &text[text.find('[')?..];
    serde_json::from_str::<Vec<Section>>(json.trim()).ok().filter(|s| !s.is_empty())
}

/// Portable fallback (and what macOS/Linux show).
fn collect_basic() -> Vec<Section> {
    use sysinfo::{Disks, System};
    let Ok(sys) = System::new_all() else { return vec![] };
    let mut out = vec![Section {
        t: "Sistema".into(),
        i: vec![
            kv("Nome do computador", System::host_name().unwrap_or_default()),
            kv("Sistema operacional", System::long_os_version().unwrap_or_default()),
            kv("Versão do kernel", System::kernel_version().unwrap_or_default()),
            kv("Arquitetura", System::cpu_arch()),
        ],
    }];
    if let Some(c) = sys.cpus().first() {
        out.push(Section {
            t: "Processador".into(),
            i: vec![
                kv("Modelo", c.brand().trim()),
                kv("Fabricante", c.vendor_id()),
                kv("Núcleos", System::physical_core_count().map(|n| n.to_string()).unwrap_or("-".into())),
                kv("Threads", sys.cpus().len()),
                kv("Frequência", ghz(c.frequency())),
            ],
        });
    }
    out.push(Section {
        t: "Memória RAM".into(),
        i: vec![kv("Total instalada", gb(sys.total_memory())), kv("Em uso", gb(sys.used_memory()))],
    });
    let disks = Disks::new_with_refreshed_list().ok();
    let mut seen = std::collections::HashSet::new();
    // macOS lists the same APFS container several times; keep one per name+size.
    let uniq = disks.iter().flat_map(|d| d.iter()).filter(|d| seen.insert((d.name().to_owned(), d.total_space())));
    for (n, d) in uniq.enumerate() {
        out.push(Section {
            t: format!("Disco {}", n + 1),
            i: vec![
                kv("Nome", d.name().to_string_lossy()),
                kv("Tipo", match d.kind() {
                    sysinfo::DiskKind::SSD => "SSD".to_string(),
                    sysinfo::DiskKind::HDD => "HD".to_string(),
                    _ => "Não informado".to_string(),
                }),
                kv("Montado em", d.mount_point().display()),
                kv("Capacidade", gb(d.total_space())),
                kv("Livre", gb(d.available_space())),
                kv("Sistema de arquivos", d.file_system().to_string_lossy()),
            ],
        });
    }
    out
}

fn collect() -> Vec<Section> {
    #[cfg(windows)]
    if let Some(s) = collect_windows() {
        return s;
    }
    collect_basic()
}

fn as_text(sections: &[Section], when: &str) -> String {
    let mut s = format!("FICHA TÉCNICA DO COMPUTADOR\nGerada em {when}\n");
    for sec in sections {
        s += &format!("\n== {} ==\n", sec.t);
        for it in &sec.i {
            s += &format!("{}: {}\n", it.k, it.v);
        }
    }
    s
}

fn now() -> String {
    // Local time without extra crates: ask the OS shell would be overkill; UTC offset ignored.
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let days = secs / 86400;
    let (y, m, d) = civil(days as i64);
    format!("{d:02}/{m:02}/{y} {:02}:{:02} (UTC)", secs % 86400 / 3600, secs % 3600 / 60)
}

fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m, d)
}

struct App {
    sections: Option<Vec<Section>>,
    rx: Option<Receiver<Vec<Section>>>,
    when: String,
    status: String,
    status_err: bool,
    shot: Option<String>,
    frames: u32,
    done: std::sync::Arc<std::sync::atomic::AtomicBool>,
    tab: usize,
    saude: saude::Saude,
    teste: teste::Teste,
    otimizar: otimizar::Otimizar,
    usb: usb::UsbTab,
    backup: backup::Backup,
    etiqueta: Option<etiqueta::Etiqueta>,
}

impl App {
    fn start(&mut self) {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(collect());
        });
        self.rx = Some(rx);
        self.sections = None;
        self.status.clear();
    }
}


impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(rx) = &self.rx {
            if let Ok(s) = rx.try_recv() {
                self.sections = Some(s);
                self.when = now();
                self.rx = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }

        // --screenshot: wait for the data, then ~120 frames, then save and quit.
        if let Some(path) = self.shot.clone() {
            ctx.request_repaint();
            if self.sections.is_some() {
                self.frames += 1;
            }
                        if self.frames == 120 {
                let done = self.done.clone();
                let c2 = ctx.clone();
                ctx.request_screenshot(move |img| {
                    save_png(&path, &img);
                    done.store(true, std::sync::atomic::Ordering::SeqCst);
                    c2.request_repaint();
                });
            }
            if self.done.load(std::sync::atomic::Ordering::SeqCst) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }

        egui::Panel::left("nav")
            .exact_size(236.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(tema::c().surface).inner_margin(egui::Margin { left: 14, right: 14, top: 22, bottom: 18 }).stroke(egui::Stroke::new(1.0, tema::c().border)))
            .show(ui, |ui| {
                // JL2 Solutions logo (white artwork; tinted dark on the light theme).
                let logo = egui::Image::new(egui::include_image!("../assets/logo.png")).fit_to_exact_size(egui::vec2(204.0, 27.0)).tint(tema::c().text);
                ui.add(logo);
                ui.add_space(6.0);
                ui.label(egui::RichText::new("FICHA TÉCNICA · DIAGNÓSTICO").size(11.0).family(tema::semi()).color(tema::c().accent_text).extra_letter_spacing(1.2));
                ui.add_space(26.0);
                tema::label(ui, "Menu");
                for (i, (g, name)) in [("clipboard-list", "Ficha técnica"), ("hard-drive", "Saúde do disco"), ("gauge", "Desempenho"), ("settings-sparkle", "Otimização"), ("usb", "Pendrive bootável"), ("archive", "Backup")].into_iter().enumerate() {
                    if tema::nav_item(ui, g, name, self.tab == i) {
                        self.tab = i;
                    }
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    let host = host_name();
                    let when = if self.sections.is_some() { format!("Analisado em {}", self.when) } else { "Analisando...".into() };
                    ui.label(egui::RichText::new(when).size(11.5).color(tema::c().muted));
                    ui.label(egui::RichText::new(host).size(13.0).family(tema::bold()).color(tema::c().text));
                    ui.add_space(2.0);
                    ui.separator();
                    ui.add_space(4.0);
                    let light = tema::is_light();
                    let (g, t) = if light { ("moon", "Tema escuro") } else { ("sun", "Tema claro") };
                    if ui.add(tema::ghost(g, t)).clicked() {
                        tema::set_light(ui.ctx(), !light);
                    }
                    ui.label(egui::RichText::new("TECNOLOGIA. SUPORTE. CONFIANÇA.").size(10.0).family(tema::semi()).color(tema::c().muted).extra_letter_spacing(0.4));
                });
            });

        egui::CentralPanel::default().frame(egui::Frame::new().fill(tema::c().bg).inner_margin(egui::Margin { left: 30, right: 30, top: 26, bottom: 10 })).show(ui, |ui| {
            if OLD_PS.get() == Some(&true) {
                banner(ui, "Este Windows tem o PowerShell 2.0, antigo demais para as análises. Instale o Windows Management Framework 5.1 (gratuito, da Microsoft; precisa do Windows 7 SP1 e do .NET 4.5.2 ou mais novo) e reinicie o computador.", |ui| {
                    if ui.add(tema::secondary("external-link", "Baixar da Microsoft")).clicked() {
                        usb::open_url(WMF_URL);
                    }
                });
            }
            match self.tab {
                1 => return self.saude.ui(ui),
                2 => return self.teste.ui(ui),
                3 => return self.otimizar.ui(ui),
                4 => return self.usb.ui(ui),
                5 => return self.backup.ui(ui),
                _ => {}
            }
            let ready = self.sections.is_some();
            let mut copy = false;
            let mut save = false;
            let mut again = false;
            let mut label = false;
            tema::page_header(ui, "Ficha técnica", "Visão completa do hardware e do sistema deste computador", |ui| {
                again = ui.add_enabled(ready, tema::primary("rotate-right", "Analisar novamente")).clicked();
                save = ui.add_enabled(ready, tema::secondary("save", "Salvar PDF")).clicked();
                label = ui.add_enabled(ready, tema::secondary("grid", "Etiqueta QR")).clicked();
                copy = ui.add_enabled(ready, tema::ghost("copy", "Copiar")).clicked();
            });
            if again {
                self.start();
            }
            if save {
                match save_pdf(self.sections.as_deref().unwrap_or_default(), &self.when) {
                    Ok(Some(msg)) => (self.status, self.status_err) = (msg, false),
                    Ok(None) => {} // dialog closed without saving
                    Err(msg) => (self.status, self.status_err) = (msg, true),
                }
            }
            if label {
                self.etiqueta = Some(etiqueta::Etiqueta::new(self.sections.as_deref().unwrap_or_default(), &self.when, &ctx));
            }
            if self.etiqueta.as_mut().is_some_and(|e| !e.ui(&ctx)) {
                self.etiqueta = None;
            }
            if copy {
                ctx.copy_text(as_text(self.sections.as_deref().unwrap_or_default(), &self.when));
                (self.status, self.status_err) = ("Ficha copiada. Cole onde quiser (Ctrl+V).".into(), false);
            }
            if !self.status.is_empty() {
                tema::badge(ui, &self.status, if self.status_err { tema::c().danger } else { tema::c().success });
                ui.add_space(10.0);
            }
            let Some(sections) = &self.sections else {
                // Skeleton loading while the hardware is read.
                ui.label(egui::RichText::new("Coletando informações do hardware e do sistema...").size(14.0).color(tema::c().muted));
                ui.add_space(12.0);
                ui.columns(2, |c| {
                    for n in 0..4 {
                        tema::skeleton(&mut c[n % 2], 5);
                    }
                });
                return;
            };
            egui::ScrollArea::vertical().show(ui, |ui| {
                tema::label(ui, "Resumo");
                summary(ui, sections);
                ui.add_space(8.0);
                tema::label(ui, "Componentes");
                let cols = if ui.available_width() > 820.0 { 2 } else { 1 };
                ui.columns(cols, |c| {
                    for (n, sec) in sections.iter().enumerate() {
                        card(&mut c[n % cols], sec, n);
                    }
                });
            });
        });
    }
}

fn find<'a>(sections: &'a [Section], sec: &str, key: &str) -> Option<&'a str> {
    sections.iter().filter(|s| s.t.starts_with(sec)).flat_map(|s| &s.i).find(|i| i.k == key).map(|i| i.v.as_str())
}

/// The four headline facts (label, value, detail), shared by the screen and the PDF.
fn highlights(s: &[Section]) -> [(&'static str, String, String); 4] {
    let disks: Vec<&str> = s.iter().filter(|x| x.t.starts_with("Disco")).filter_map(|x| x.i.iter().find(|i| i.k == "Capacidade")).map(|i| i.v.as_str()).collect();
    let disk_types: Vec<&str> = s.iter().filter(|x| x.t.starts_with("Disco")).filter_map(|x| x.i.iter().find(|i| i.k == "Tipo")).map(|i| i.v.as_str()).collect();
    let os = find(s, "Windows", "Edição").or(find(s, "Sistema", "Sistema operacional")).unwrap_or("-");
    let os_sub = find(s, "Windows", "Versão").map(|v| format!("Versão {v}")).or(find(s, "Sistema", "Arquitetura").map(String::from)).unwrap_or_default();
    let cpu_sub = match (find(s, "Processador", "Núcleos"), find(s, "Processador", "Threads")) {
        (Some(c), Some(t)) => format!("{c} núcleos · {t} threads"),
        _ => String::new(),
    };
    let ram_sub = [find(s, "Memória", "Tipo"), find(s, "Memória", "Capacidade máxima suportada").map(|m| m)]
        .iter()
        .enumerate()
        .filter_map(|(i, v)| v.map(|v| if i == 1 { format!("máx. {v}") } else { v.to_string() }))
        .collect::<Vec<_>>()
        .join(" · ");
    [
        ("Processador", find(s, "Processador", "Modelo").unwrap_or("-").to_string(), cpu_sub),
        ("Memória RAM", find(s, "Memória", "Total instalada").unwrap_or("-").to_string(), ram_sub),
        ("Armazenamento", disks.join(" + "), disk_types.join(" · ")),
        ("Sistema", os.to_string(), os_sub),
    ]
}

/// Four highlight tiles at the top of the sheet.
fn summary(ui: &mut egui::Ui, s: &[Section]) {
    let tiles: Vec<_> = ["cpu", "layers", "hard-drive", "window"].into_iter().zip(highlights(s)).map(|(g, (l, v, sub))| (g, l, v, sub)).collect();
    let cols = if ui.available_width() > 900.0 { 4 } else { 2 };
    let w = (ui.available_width() - 14.0 * (cols as f32 - 1.0)) / cols as f32;
    for row in tiles.chunks(cols) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            for (g, l, v, sub) in row {
                tema::tile(ui, g, l, v, sub, w);
            }
        });
        ui.add_space(14.0);
    }
}

fn card(ui: &mut egui::Ui, sec: &Section, id: usize) {
    tema::section_card(ui, sec, id);
}

/// Asks where to save the formatted PDF (native "Salvar como" window), writes it and opens it.
/// Ok(None) when the person closes the window without saving.
fn save_pdf(sections: &[Section], when: &str) -> Result<Option<String>, String> {
    let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or(".".into());
    let desk = std::path::Path::new(&home).join("Desktop");
    let dir = if desk.is_dir() { desk } else { home.into() };
    let host = sysinfo::System::host_name().unwrap_or("computador".into());
    let safe: String = host.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '.' { c } else { '_' }).collect();
    let Some(mut path) = rfd::FileDialog::new()
        .set_title("Salvar ficha técnica em PDF")
        .set_directory(&dir)
        .set_file_name(format!("Ficha tecnica - {safe}.pdf"))
        .add_filter("Documento PDF", &["pdf"])
        .save_file()
    else {
        return Ok(None);
    };
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
        path.set_extension("pdf");
    }
    let bytes = pdf::build(sections, &highlights(sections), when, &host);
    std::fs::write(&path, bytes).map_err(|e| format!("Não foi possível salvar o PDF em {}: {e}", path.display()))?;
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(&path).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(&path).spawn();
    Ok(Some(format!("PDF salvo em {}", path.display())))
}

/// Whether this process runs elevated (Windows); other systems answer false.
fn is_admin() -> bool {
    #[cfg(windows)]
    {
        #[link(name = "shell32")]
        unsafe extern "system" {
            fn IsUserAnAdmin() -> i32;
        }
        // SAFETY: no arguments, only reads the process token.
        unsafe { IsUserAnAdmin() != 0 }
    }
    #[cfg(not(windows))]
    false
}

/// Restarts the program elevated, on the given tab, and closes this copy.
#[cfg(windows)]
fn relaunch_as_admin(ctx: &egui::Context, tab: usize) {
    let Ok(exe) = std::env::current_exe() else { return };
    let exe = exe.display().to_string().replace('\'', "''");
    let ok = ps_command(&format!("Start-Process -FilePath '{exe}' -ArgumentList '--tab','{tab}' -Verb RunAs"))
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

/// Warning banner (amber) with an icon.
fn notice(ui: &mut egui::Ui, text: &str) {
    banner(ui, text, |_| {});
}

/// Warning banner with an "Abrir como administrador" button that reopens the program on `tab`.
#[cfg_attr(not(windows), allow(unused_variables))]
fn admin_notice(ui: &mut egui::Ui, text: &str, tab: usize) {
    banner(ui, text, |ui| {
        #[cfg(windows)]
        if ui.add(tema::secondary("shield-check", "Abrir como administrador")).clicked() {
            relaunch_as_admin(ui.ctx(), tab);
        }
    });
}

fn banner(ui: &mut egui::Ui, text: &str, extra: impl FnOnce(&mut egui::Ui)) {
    let w = tema::c().warning;
    egui::Frame::new()
        .fill(w.gamma_multiply(0.12))
        .stroke(egui::Stroke::new(1.0, w.gamma_multiply(0.5)))
        .corner_radius(tema::R_MD)
        .inner_margin(14)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                tema::inline(ui, "triangle-warning", w);
                ui.label(text);
                extra(ui);
            });
        });
    ui.add_space(14.0);
}

fn save_png(path: &str, img: &egui::ColorImage) {
    let Ok(f) = std::fs::File::create(path) else { return };
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), img.resolution()[0] as u32, img.resolution()[1] as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let bytes: Vec<u8> = img.pixels().iter().flat_map(|p| p.to_array()).collect();
    if let Ok(mut w) = enc.write_header() {
        let _ = w.write_image_data(&bytes);
    }
}

#[test]
fn b64_matches_rfc4648() {
    assert_eq!(b64(b"f"), "Zg==");
    assert_eq!(b64(b"fo"), "Zm8=");
    assert_eq!(b64(b"foobar"), "Zm9vYmFy");
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    let tab = args.iter().position(|a| a == "--tab").and_then(|i| args.get(i + 1)?.parse().ok()).unwrap_or(0usize).min(5);
    let shot = args.iter().position(|a| a == "--screenshot").and_then(|i| args.get(i + 1).cloned());

    let mut vp = egui::ViewportBuilder::default().with_inner_size([1160.0, 780.0]).with_min_inner_size([900.0, 600.0]).with_title("Ficha Técnica do Computador");
    let mut opts = eframe::NativeOptions::default();
    if shot.is_some() {
        vp = vp.with_active(false);
        #[cfg(windows)]
        {
            vp = vp.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            opts.event_loop_builder = Some(Box::new(|b| {
                b.with_activate_ignoring_other_apps(false);
            }));
        }
    }
    opts.viewport = vp;

    #[cfg(windows)]
    std::thread::spawn(|| {
        let major = run_ps("$PSVersionTable.PSVersion.Major").and_then(|o| o.trim().parse::<u32>().ok());
        let _ = OLD_PS.set(major.is_some_and(|m| m < 3));
    });
    let res = eframe::run_native(
        "Ficha Técnica do Computador",
        opts,
        Box::new(move |cc| {
            tema::apply(&cc.egui_ctx);
            egui_extras::install_image_loaders(&cc.egui_ctx);
            let mut app = App { sections: None, rx: None, when: String::new(), status: String::new(), status_err: false, shot, frames: 0, done: Default::default(), tab, saude: Default::default(), teste: Default::default(), otimizar: Default::default(), usb: Default::default(), backup: Default::default(), etiqueta: None };
            app.start();
            Ok(Box::new(app))
        }),
    );
    // Even if the window closed without dropping the app, no rclone may outlive it.
    backup::stop_all();
    res
}

/// Windows 7 (build 7600/7601; Windows 8 is 9200). Its missing Windows 8+ commands get fallbacks.
fn is_win7() -> bool {
    static W: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *W.get_or_init(|| cfg!(windows) && sysinfo::System::kernel_version().ok().and_then(|v| v.rsplit('.').next()?.trim().parse::<u32>().ok()).is_some_and(|b| b < 9200))
}

/// Set at start-up when Windows PowerShell is older than 3.0 (a Windows 7 without WMF 5.1): the scripts can't run.
static OLD_PS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
const WMF_URL: &str = "https://www.microsoft.com/en-us/download/details.aspx?id=54616";

/// Computer name, read once (the sidebar draws it every frame).
fn host_name() -> &'static str {
    static H: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    H.get_or_init(|| sysinfo::System::host_name().unwrap_or_default())
}
