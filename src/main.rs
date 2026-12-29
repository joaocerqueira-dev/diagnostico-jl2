#![windows_subsystem = "windows"]

use eframe::egui;
use serde::Deserialize;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

#[cfg(any(windows, test))]
mod nvme;
#[cfg(any(windows, test))]
mod sensor;
mod otimizar;
mod pdf;
mod saude;
mod tema;
mod teste;
mod usb;
mod backup;
mod etiqueta;
mod velocidade;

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

/// The script without comment lines and indentation: Windows takes at most 32,767 characters in a command line, and each
/// one of the script becomes 2.7 of them. Safe because no script here has a text that spans lines (see the test).
#[cfg_attr(not(windows), allow(dead_code))]
fn lean(script: &str) -> String {
    script.lines().map(str::trim_start).filter(|l| !l.is_empty() && !l.starts_with('#')).collect::<Vec<_>>().join("\n")
}

/// Builds a hidden PowerShell process running `script` (Windows only).
#[cfg(windows)]
fn ps_command(script: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    let utf16: Vec<u8> = lean(script).encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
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

/// Seconds from UTC to the clock of this computer. Asked once.
fn utc_offset() -> i64 {
    static OFFSET: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *OFFSET.get_or_init(|| {
        #[cfg(windows)]
        {
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn FileTimeToLocalFileTime(utc: *const u64, local: *mut u64) -> i32;
            }
            // Any date will do: Windows applies today's offset to all of them. In tenths of microseconds.
            let (utc, mut local) = (130_000_000_000_000_000u64, 0u64);
            // SAFETY: both point to 8 bytes (a FILETIME) that outlive the call.
            let ok = unsafe { FileTimeToLocalFileTime(&utc, &mut local) } != 0;
            if ok { (local as i64 - utc as i64) / 10_000_000 } else { 0 }
        }
        #[cfg(not(windows))]
        {
            // "-0300"
            let out = std::process::Command::new("date").arg("+%z").output().ok();
            let n = out.and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<i64>().ok()).unwrap_or(0);
            (n / 100 * 60 + n % 100) * 60
        }
    })
}

/// A time since 1970, moved from UTC.
fn shift(t: Duration, offset: i64) -> Duration {
    let by = Duration::from_secs(offset.unsigned_abs());
    if offset < 0 { t.saturating_sub(by) } else { t + by }
}

/// A time since 1970 as the clock of this computer shows it: what people read is never in UTC.
fn local(t: Duration) -> Duration {
    shift(t, utc_offset())
}

fn clock(t: Duration) -> String {
    let secs = t.as_secs();
    let (y, m, d) = civil((secs / 86400) as i64);
    format!("{d:02}/{m:02}/{y} {:02}:{:02}", secs % 86400 / 3600, secs % 3600 / 60)
}

fn now() -> String {
    clock(local(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default()))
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
    closing: Closing,
    /// The size of the screen was already looked at.
    placed: bool,
}

/// What happens to the window when there is work that can't just be dropped.
#[derive(PartialEq, Debug)]
enum Closing {
    No,
    /// The person asked to close and hasn't answered yet.
    Asking,
    /// Canceled at this time: closes when the work stops.
    Waiting(Instant),
    /// Nothing holds the window any more.
    Now,
}

/// How long closing waits for the canceled work before ending it by force.
const CLOSE_LIMIT: Duration = Duration::from_secs(15);

impl App {
    fn new(shot: Option<String>, tab: usize) -> Self {
        App { sections: None, rx: None, when: String::new(), status: String::new(), status_err: false, shot, frames: 0, done: Default::default(), tab, saude: Default::default(), teste: Default::default(), otimizar: Default::default(), usb: Default::default(), backup: Default::default(), etiqueta: None, closing: Closing::No, placed: false }
    }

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


impl App {
    /// "Fechar o programa?" and, after the yes, the wait for the canceled work.
    fn closing_modal(&mut self, ctx: &egui::Context) {
        if !matches!(self.closing, Closing::Asking | Closing::Waiting(_)) {
            return;
        }
        let waiting = self.closing != Closing::Asking;
        let p = tema::c();
        let (mut yes, mut no) = (false, false);
        egui::Modal::new(egui::Id::unique("closing")).frame(tema::card(false).inner_margin(24)).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.horizontal(|ui| {
                tema::icon(ui, "triangle-warning", p.danger, 40.0);
                ui.label(egui::RichText::new(if waiting { "Encerrando..." } else { "Fechar o programa?" }).size(20.0).family(tema::bold()));
            });
            ui.add_space(10.0);
            if waiting {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().color(p.accent));
                    ui.label(format!("O programa fecha sozinho assim que o trabalho parar (no máximo {} segundos).", CLOSE_LIMIT.as_secs()));
                });
                return;
            }
            if self.usb.writing() {
                ui.label("A gravação do pendrive será interrompida. Se ele já começou a ser apagado, ficará incompleto: formate-o antes de usar.");
                ui.add_space(8.0);
            }
            if self.backup.running() {
                ui.label("O backup será interrompido e ficará incompleto: não formate este computador contando com ele.");
                ui.add_space(8.0);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                yes = ui.add(tema::danger("stop", "Interromper e fechar")).clicked();
                no = ui.add(tema::ghost("rotate-right", "Continuar trabalhando")).clicked();
            });
        });
        if yes {
            self.usb.cancel();
            self.backup.cancel();
            self.closing = Closing::Waiting(Instant::now());
            ctx.request_repaint();
        } else if no || (!waiting && ctx.input(|i| i.key_pressed(egui::Key::Escape))) {
            self.closing = Closing::No;
        }
    }
}

/// Whatever way the window closed, no script may go on writing to the drive. `Backup` does the same for rclone.
impl Drop for App {
    fn drop(&mut self) {
        self.usb.stop_now();
    }
}

impl eframe::App for App {
    /// Runs before every frame, and also while the window is minimized, when `ui` doesn't.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Before the first drawing: on a small screen the window takes all of it, and Windows itself leaves the taskbar out.
        if !self.placed {
            if let (Some(screen), Some(inner), Some(outer)) = ctx.input(|i| (i.viewport().monitor_size, i.viewport().inner_rect, i.viewport().outer_rect)) {
                self.placed = true;
                if self.shot.is_none() {
                    ctx.send_viewport_cmd(if fits(inner.size(), screen) { egui::ViewportCommand::OuterPosition(above_the_taskbar(inner, outer)) } else { egui::ViewportCommand::Maximized(true) });
                }
            }
        }
        // Jobs only start in `ui`, on this same thread, so these are still true when a button is clicked.
        self.usb.backup_running = self.backup.running();
        self.backup.usb_writing = self.usb.writing();
        let working = self.usb.writing() || self.backup.running();
        WORKING.store(working, Relaxed);
        self.saude.speed.poll(ctx);
        self.saude.speed.blocked = working || self.teste.running();
        if !working {
            match self.closing {
                Closing::Waiting(_) => {
                    self.closing = Closing::Now;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Closing::Asking => self.closing = Closing::No,
                _ => {}
            }
            return;
        }
        if self.closing != Closing::Now && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.closing == Closing::No {
                self.closing = Closing::Asking;
                // Closed from the taskbar: the question has to be seen.
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
        }
        if let Closing::Waiting(since) = self.closing {
            ctx.request_repaint_after(Duration::from_millis(200));
            if since.elapsed() >= CLOSE_LIMIT {
                self.usb.stop_now();
                self.closing = Closing::Now;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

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
            // The other jobs would fight the speed test for the disk and the processor, and spoil its numbers.
            if self.saude.speed.running() && (2..=5).contains(&self.tab) {
                notice(ui, "Há um teste de velocidade do disco em andamento. Espere terminar, ou pare o teste na aba Saúde do disco.");
                ui.disable();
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
        self.closing_modal(&ctx);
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
        // The new copy wouldn't know about the work of this one, which has to close.
        if ui.add_enabled(!WORKING.load(Relaxed), tema::secondary("shield-check", "Abrir como administrador")).on_disabled_hover_text("Espere o backup ou a gravação terminar.").clicked() {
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

#[test]
fn lean_scripts_do_the_same() {
    assert_eq!(lean("# note\nif ($a) {\n    # note\n\n    'x #1'  # note\n}\n"), "if ($a) {\n'x #1'  # note\n}");
    let scripts = [
        include_str!("coletar.ps1"),
        include_str!("saude.ps1"),
        include_str!("temperatura.ps1"),
        include_str!("usb_gravar.ps1"),
        include_str!("usb_listar.ps1"),
    ];
    for line in scripts.iter().flat_map(|s| s.lines()) {
        // A text still open at the end of the line would go on in the next one, where spaces and "#" matter.
        let (mut open, mut last) = (None, ' ');
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            match open {
                None if c == '#' && " \t;{(".contains(last) => break,
                None if c == '\'' || c == '"' => open = Some(c),
                Some(q) if c == q => open = None,
                _ if c == '`' && open != Some('\'') => assert!(chars.next().is_some(), "goes on in the next line: {line}"),
                _ => {}
            }
            last = c;
        }
        assert_eq!(open, None, "{line}");
    }
}

/// Whether a window of this size leaves room for the taskbar and its own title.
fn fits(window: egui::Vec2, screen: egui::Vec2) -> bool {
    window.x <= screen.x && window.y + 80.0 <= screen.y
}

/// The taskbar, 40 points high in Windows 10 and 48 in 11.
const TASKBAR: f32 = 48.0;

/// eframe puts the middle of the drawing in the middle of the screen, and forgets the title of the window and the taskbar.
fn above_the_taskbar(inner: egui::Rect, outer: egui::Rect) -> egui::Pos2 {
    outer.min - egui::vec2(0.0, (TASKBAR + outer.height() - inner.height()) / 2.0)
}

/// Regression: at 1920 x 1080 and 125%, the bottom of the window opened below the screen.
#[test]
fn the_window_opens_inside_the_screen() {
    let window = egui::vec2(1160.0, 740.0);
    let screen = |x: f32, y: f32, zoom: f32| egui::vec2(x / zoom, y / zoom);
    assert!(fits(window, screen(1920.0, 1080.0, 1.0)) && fits(window, screen(1920.0, 1080.0, 1.25)));
    assert!(!fits(window, screen(1920.0, 1080.0, 1.5)) && !fits(window, screen(1366.0, 768.0, 1.0)) && !fits(window, screen(1024.0, 768.0, 1.0)));
    // Where eframe opens it, with 31 points of title.
    for s in [screen(1920.0, 1080.0, 1.0), screen(1920.0, 1080.0, 1.25), egui::vec2(1160.0, 820.0)] {
        let top = (s.y - window.y) / 2.0;
        let outer = egui::Rect::from_min_size(egui::pos2(0.0, top), window + egui::vec2(0.0, 31.0));
        let y = above_the_taskbar(egui::Rect::from_min_size(egui::pos2(0.0, top + 31.0), window), outer).y;
        assert!(y >= 0.0 && y + outer.height() <= s.y - TASKBAR, "{s:?}: {y}");
    }
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    let tab = args.iter().position(|a| a == "--tab").and_then(|i| args.get(i + 1)?.parse().ok()).unwrap_or(0usize).min(5);
    let shot = args.iter().position(|a| a == "--screenshot").and_then(|i| args.get(i + 1).cloned());

    let mut vp = egui::ViewportBuilder::default().with_inner_size([1160.0, 740.0]).with_min_inner_size([900.0, 600.0]).with_title("Ficha Técnica do Computador");
    let mut opts = eframe::NativeOptions { centered: true, ..Default::default() };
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
            let mut app = App::new(shot, tab);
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

/// A backup or a drive is being written (see `App::logic`).
static WORKING: AtomicBool = AtomicBool::new(false);

/// Set at start-up when Windows PowerShell is older than 3.0 (a Windows 7 without WMF 5.1): the scripts can't run.
static OLD_PS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
const WMF_URL: &str = "https://www.microsoft.com/en-us/download/details.aspx?id=54616";

/// Computer name, read once (the sidebar draws it every frame).
fn host_name() -> &'static str {
    static H: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    H.get_or_init(|| sysinfo::System::host_name().unwrap_or_default())
}

/// The whole program without a window, run the way eframe does.
#[cfg(test)]
struct Window {
    app: App,
    ctx: egui::Context,
    /// The window was asked to close: the X, or the program itself in the last frame.
    close: bool,
    closed: bool,
}

#[cfg(test)]
impl Window {
    fn new(tab: usize) -> Self {
        let ctx = egui::Context::default();
        tema::apply(&ctx);
        Window { app: App::new(None, tab), ctx, close: false, closed: false }
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
        use eframe::App;
        assert!(!self.closed, "nothing runs after the window closed");
        let close = std::mem::take(&mut self.close);
        let mut raw = egui::RawInput { events, ..Default::default() };
        if close {
            raw.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().events.push(egui::ViewportEvent::Close);
        }
        let app = &mut self.app;
        let mut frame = eframe::Frame::_new_kittest();
        let mut out = self.ctx.run_ui(raw, |ui| {
            app.logic(ui.ctx(), &mut frame);
            app.ui(ui, &mut frame);
        });
        out.textures_delta.clear();
        let commands = &out.viewport_output[&egui::ViewportId::ROOT].commands;
        self.closed = close && !commands.contains(&egui::ViewportCommand::CancelClose);
        self.close = commands.contains(&egui::ViewportCommand::Close);
        out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some((t.galley.text().to_string(), t.pos + t.galley.size() / 2.0)) } else { None }).collect()
    }

    /// A modal needs a few frames to show up.
    fn texts(&mut self) -> String {
        self.frame(vec![]);
        self.frame(vec![]);
        self.frame(vec![]).into_iter().map(|(t, _)| t + "\n").collect()
    }

    /// How far the texts go in a window of this width.
    fn right_edge(&mut self, width: f32) -> f32 {
        let mut right = 0.0;
        for _ in 0..4 {
            let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 780.0))), ..Default::default() };
            let app = &mut self.app;
            let mut frame = eframe::Frame::_new_kittest();
            let mut out = self.ctx.run_ui(raw, |ui| eframe::App::ui(app, ui, &mut frame));
            out.textures_delta.clear();
            right = out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.rect.right() + t.pos.x) } else { None }).fold(0.0, f32::max);
        }
        right
    }

    fn click(&mut self, label: &str) {
        self.texts();
        let pos = self.frame(vec![]).into_iter().rev().find(|(t, _)| t == label).unwrap_or_else(|| panic!("no \"{label}\" on the screen")).1;
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.frame(vec![egui::Event::PointerMoved(pos)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
    }
}

/// Regression: the sheet, the PDF and the name of the backups were in UTC: at 22:08 in Brazil they said 01:08 of the next day.
#[test]
fn times_are_the_ones_of_the_clock() {
    let utc = Duration::from_secs(1_798_506_480);
    assert_eq!((clock(utc), clock(shift(utc, -3 * 3600)), clock(shift(utc, 19_800))), ("29/12/2026 01:08".into(), "28/12/2026 22:08".into(), "29/12/2026 06:38".into()));
    // Real offsets are whole quarters of an hour, from -12 to +14.
    assert!(utc_offset() % 900 == 0 && (-12 * 3600..=14 * 3600).contains(&utc_offset()), "{}", utc_offset());
    #[cfg(windows)]
    {
        let read = || run_ps("Get-Date -Format 'dd/MM/yyyy HH:mm'").unwrap().trim().replace('-', "/");
        let (before, ours, after) = (read(), now(), read());
        assert!(ours == before || ours == after, "{before} | {ours} | {after}");
    }
}

/// Regression: with the apps of Windows in the light theme, egui changed to a style without our colours after the first
/// frame, and every text without a colour of its own was dark on dark.
#[test]
fn colours_dont_depend_on_the_theme_of_windows() {
    for system in [egui::Theme::Light, egui::Theme::Dark] {
        let ctx = egui::Context::default();
        tema::apply(&ctx);
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput { system_theme: Some(system), ..Default::default() }, |_| {});
            out.textures_delta.clear();
        }
        let style = ctx.global_style();
        assert!(style.visuals.override_text_color.is_some() && style.visuals.dark_mode, "{system:?}");
        assert_eq!(style.text_styles[&egui::TextStyle::Body].size, 15.0, "{system:?}");
    }
}

/// Regression: the labels of the first screen of "Desempenho" didn't go to a second line, and pushed the card out of the window.
#[test]
fn first_screens_fit_in_the_window() {
    for (tab, width) in [(1, 900.0), (1, 1160.0), (2, 900.0), (2, 1160.0)] {
        let right = Window::new(tab).right_edge(width);
        assert!(right > width / 2.0 && right <= width - 30.0, "tab {tab}: text up to {right} of {width}");
    }
}

/// Regression: a backup could start on the drive being erased, and the other way around.
#[test]
fn backup_and_drive_exclude_each_other() {
    let root = std::env::temp_dir().join(format!("jl2-lock-{}", std::process::id()));
    let (src, dst) = (root.join("src"), root.join("dst"));
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(&dst).unwrap();
    for step in [0, 1, 2] {
        let mut w = Window::new(5);
        backup::fill(&mut w.app.backup, &src, &dst);
        let (_, end) = usb::fake_job(&mut w.app.usb, step, false);
        for canceling in [false, true] {
            if canceling && step > 0 {
                w.app.usb.cancel();
            }
            w.click("Iniciar backup");
            let texts = w.texts();
            assert!(texts.contains("Um pendrive está sendo gravado"), "step {step}: {texts}");
            assert!(texts.contains("Iniciar backup") && std::fs::read_dir(&dst).unwrap().next().is_none(), "step {step}: {texts}");
        }
        end();
        assert!(!w.texts().contains("Um pendrive está sendo gravado"));
        w.click("Iniciar backup");
        let t0 = Instant::now();
        while w.app.backup.running() {
            assert!(t0.elapsed().as_secs() < 30);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(w.texts().contains("Backup concluído"));
        std::fs::remove_dir_all(&dst).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
    }
    // Only a download: nothing to wait for.
    let mut w = Window::new(5);
    let _job = usb::fake_job(&mut w.app.usb, 0, true);
    assert!(!w.texts().contains("Um pendrive está sendo gravado"));
    // The other way around, also while canceling. A cloud backup may be reading from the drive.
    for cloud in [false, true] {
        let mut w = Window::new(4);
        let (_, end) = backup::fake_job(&mut w.app.backup, cloud);
        assert!(w.texts().contains("Há um backup em andamento"), "cloud={cloud}");
        w.app.backup.cancel();
        assert!(w.texts().contains("Há um backup em andamento"), "cloud={cloud}");
        end();
        assert!(!w.texts().contains("Há um backup em andamento"));
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Regression: closing left PowerShell, robocopy and DISM writing to the drive.
#[test]
fn closing_with_work_running_asks_cancels_and_waits() {
    for (job, what) in [(0, "gravação do pendrive"), (1, "backup"), (2, "backup")] {
        let start = |w: &mut Window| -> (Box<dyn Fn() -> bool>, Box<dyn Fn()>) {
            if job == 0 {
                let (canceled, end) = usb::fake_job(&mut w.app.usb, 2, false);
                (Box::new(canceled), Box::new(end))
            } else {
                let (canceled, end) = backup::fake_job(&mut w.app.backup, job == 2);
                (Box::new(canceled), Box::new(end))
            }
        };
        let mut w = Window::new(0);
        let (canceled, end) = start(&mut w);
        w.close = true;
        let texts = w.texts();
        assert!(!w.closed && !canceled(), "job {job}");
        assert!(texts.contains("Fechar o programa?") && texts.contains(&format!("{what} será interrompid")), "{texts}");
        // Changed their mind.
        w.click("Continuar trabalhando");
        assert!(!w.texts().contains("Fechar o programa?") && !canceled());
        // Now for real: the X again while it waits changes nothing.
        w.close = true;
        w.click("Interromper e fechar");
        assert!(canceled(), "job {job}");
        w.close = true;
        assert!(w.texts().contains("Encerrando"));
        assert!(!w.closed, "job {job}: closed with the work still running");
        end();
        w.frame(vec![]);
        w.frame(vec![]);
        assert!(w.closed, "job {job}: stayed open after the work stopped");

        // Work that never stops can't hold the window forever.
        let mut w = Window::new(0);
        let (canceled, _end) = start(&mut w);
        w.app.closing = Closing::Waiting(Instant::now() - CLOSE_LIMIT + Duration::from_secs(5));
        w.texts();
        assert!(!w.closed);
        w.app.closing = Closing::Waiting(Instant::now() - CLOSE_LIMIT);
        w.frame(vec![]);
        w.frame(vec![]);
        assert!(w.closed, "job {job}: held after the limit");
        assert!(job != 0 || canceled(), "the write script was left running");
    }
}

/// --screenshot and "Abrir como administrador" close the window by themselves.
#[test]
fn closing_without_work_is_immediate() {
    let mut w = Window::new(0);
    w.close = true;
    w.frame(vec![]);
    assert!(w.closed);
    // A download erases nothing.
    let mut w = Window::new(0);
    let _job = usb::fake_job(&mut w.app.usb, 0, true);
    w.close = true;
    w.frame(vec![]);
    assert!(w.closed);
    // The work ended while the question was open: nothing left to ask, and the result stays on the screen.
    let mut w = Window::new(0);
    let (_, end) = backup::fake_job(&mut w.app.backup, false);
    w.close = true;
    assert!(w.texts().contains("Fechar o programa?"));
    end();
    assert!(!w.texts().contains("Fechar o programa?") && !w.closed);
}

/// The speed test, the processor test, the backup and the drive never run at the same time.
#[test]
fn speed_test_runs_alone() {
    let mut w = Window::new(1);
    w.app.saude.speed = velocidade::Velocidade::fake(&["C:\\"]);
    assert!(!w.texts().contains("Espere o backup"));
    let (_, end) = backup::fake_job(&mut w.app.backup, false);
    assert!(w.texts().contains("Espere o backup"));
    end();
    assert!(!w.texts().contains("Espere o backup"));

    let end = w.app.saude.speed.fake_job();
    for (tab, button) in [(2, "Iniciar teste"), (5, "Iniciar backup")] {
        w.app.tab = tab;
        assert!(w.texts().contains("Há um teste de velocidade do disco em andamento"), "tab {tab}");
        w.click(button);
        assert!(!w.app.teste.running() && !w.app.backup.running(), "tab {tab}");
    }
    // It ended with another tab open.
    end();
    w.app.tab = 2;
    assert!(!w.texts().contains("Há um teste de velocidade"));
    // Now the other way around.
    w.click("Iniciar teste");
    assert!(w.app.teste.running());
    w.app.tab = 1;
    assert!(w.texts().contains("Espere o backup"));
    w.app.tab = 2;
    w.click("Parar");
}
