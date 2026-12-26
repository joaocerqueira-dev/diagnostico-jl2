//! Performance / stress test tab: loads every core and records the temperature.
use super::{Section, card, kv};
use eframe::egui;
use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SINGLE_SECS: u64 = 8;
const LIMIT_C: f32 = 100.0; // stop early above this
/// The reader answers every second; a slow round of the sensors may take a few more.
#[cfg(any(windows, test))]
const STALE: Duration = Duration::from_secs(10);

#[derive(Clone, Copy)]
struct Sample {
    t: f32,
    temp: Option<f32>,
    cpu: f32,
}

#[derive(Default)]
struct Shared {
    phase: String,
    samples: Vec<Sample>,
    rates: Vec<f64>, // multi-core work units per second, one per second
    single: Option<f64>,
    multi: Option<f64>,
    idle_temp: Option<f32>,
    finished: bool,
    note: String,
    source: String,
}

#[cfg_attr(not(windows), allow(dead_code))]
pub struct Teste {
    minutes: u64,
    stop: Arc<AtomicBool>,
    shared: Arc<Mutex<Shared>>,
    started: Option<Instant>,
    running: bool,
    install_rx: Option<std::sync::mpsc::Receiver<String>>,
    install_msg: String,
}

impl Default for Teste {
    fn default() -> Self {
        Self { minutes: 3, stop: Default::default(), shared: Default::default(), started: None, running: false, install_rx: None, install_msg: String::new() }
    }
}

/// One work unit: integer + floating point mix the compiler can't skip.
fn work(stop: &AtomicBool, ops: &AtomicU64) {
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let mut f = 1.5f64;
    while !stop.load(Relaxed) {
        for _ in 0..100_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            f = f.sqrt() * 1.5 + (x & 0xff) as f64 * 1e-6;
        }
        black_box((x, f));
        ops.fetch_add(1, Relaxed);
    }
}

/// "54.5|sensor do processador" -> (54.5, source); "x" or nonsense -> None.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse_reading(line: &str) -> Option<(f32, String)> {
    let (t, src) = line.trim().split_once('|')?;
    let t: f32 = t.parse().ok()?;
    (t > 0.0 && t < 150.0).then(|| (t, src.to_string()))
}

#[test]
fn parse_reading_works() {
    assert_eq!(parse_reading("54.5|sensor do processador\r"), Some((54.5, "sensor do processador".into())));
    assert_eq!(parse_reading("x"), None);
    assert_eq!(parse_reading("-273.1|zona"), None);
}

/// The last reading and when it came.
#[cfg(any(windows, test))]
type Latest = Arc<Mutex<Option<(Instant, f32, String)>>>;

/// Keeps `latest` up to date with what the reader script prints, until it ends.
#[cfg(any(windows, test))]
fn follow_readings(out: impl std::io::Read, latest: &Latest) {
    use std::io::BufRead;
    for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
        *latest.lock().unwrap() = parse_reading(&line).map(|(t, src)| (Instant::now(), t, src));
    }
    *latest.lock().unwrap() = None;
}

/// The reading, while it still says how hot the processor is now.
#[cfg(any(windows, test))]
fn current(latest: &Latest, now: Instant) -> Option<(f32, String)> {
    latest.lock().unwrap().clone().filter(|(at, ..)| now.saturating_duration_since(*at) <= STALE).map(|(_, t, src)| (t, src))
}

/// `temperatura.ps1` with its parameter.
#[cfg(any(windows, test))]
fn reader_script() -> String {
    format!("$DonoId = {}\n{}", std::process::id(), include_str!("temperatura.ps1"))
}

/// Regression: with the reader dead or stuck, the last temperature stayed on the chart and hid the 100 °C limit.
#[test]
fn an_old_reading_is_not_the_current_temperature() {
    let latest = Latest::default();
    let t0 = Instant::now();
    let after = |secs| current(&latest, t0 + Duration::from_secs(secs));
    assert_eq!(after(0), None);
    *latest.lock().unwrap() = Some((t0, 80.0, "sensor".into()));
    assert_eq!(after(0), Some((80.0, "sensor".into())));
    // A slow round of the sensors is normal.
    assert_eq!(after(9), Some((80.0, "sensor".into())));
    assert_eq!(after(11), None);
    // The script answered, then died.
    follow_readings(&b"98.0|sensor\r\n99.0|sensor\r\n"[..], &latest);
    assert_eq!(current(&latest, Instant::now()), None);
}

/// Regression: closing the program in the middle of the test left the reader running for ever.
#[test]
fn reader_script_ends_with_the_program() {
    let s = reader_script();
    let mut rest = s.strip_prefix(&format!("$DonoId = {}\n", std::process::id())).expect("no process id");
    // In this order: hold the program's process, read, wait on it every round, release the sensors.
    for step in ["GetProcessById($DonoId)", "if (-not $dono.Handle) { exit }", "do {", "} while (-not $dono.WaitForExit(900))", "$lhm.Close()"] {
        rest = rest.split_once(step).unwrap_or_else(|| panic!("fora do lugar: {step}")).1;
    }
    assert!(!s.contains("while ($true)"));
}

/// Reads the hottest temperature sensor the system exposes, in °C.
struct Thermo {
    #[cfg(windows)]
    latest: Latest,
    #[cfg(windows)]
    child: Option<std::process::Child>,
    #[cfg(not(windows))]
    comps: Option<sysinfo::Components>,
}

impl Thermo {
    #[cfg(windows)]
    fn new() -> Self {
        // One long-lived PowerShell prints "°C|source" (or "x") every second.
        let latest = Latest::default();
        let child = super::ps_command(&reader_script()).stdout(std::process::Stdio::piped()).spawn().ok().map(|mut c| {
            let out = c.stdout.take().unwrap();
            let l = latest.clone();
            std::thread::spawn(move || follow_readings(out, &l));
            c
        });
        Self { latest, child }
    }
    #[cfg(windows)]
    fn read(&mut self) -> Option<(f32, String)> {
        current(&self.latest, Instant::now())
    }

    #[cfg(not(windows))]
    fn new() -> Self {
        Self { comps: sysinfo::Components::new_with_refreshed_list().ok() }
    }
    #[cfg(not(windows))]
    fn read(&mut self) -> Option<(f32, String)> {
        let c = self.comps.as_mut()?;
        c.refresh(false);
        let t = c.iter().filter_map(|c| c.temperature()).filter(|t| *t > 0.0 && *t < 150.0).reduce(f32::max)?;
        Some((t, "sensores do sistema".into()))
    }
}

#[cfg(windows)]
impl Drop for Thermo {
    fn drop(&mut self) {
        if let Some(c) = &mut self.child {
            let _ = c.kill();
        }
    }
}

fn run(minutes: u64, stop: Arc<AtomicBool>, sh: Arc<Mutex<Shared>>, ctx: egui::Context) {
    let set = |f: &dyn Fn(&mut Shared)| {
        f(&mut sh.lock().unwrap());
        ctx.request_repaint();
    };
    let t0 = Instant::now();
    let mut thermo = Thermo::new();
    let mut sys = sysinfo::System::new().ok();
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);

    // Sample once a second; returns false when the test must stop.
    let mut sample = |sh: &Arc<Mutex<Shared>>| -> Option<f32> {
        std::thread::sleep(Duration::from_secs(1));
        let reading = thermo.read();
        let temp = reading.as_ref().map(|r| r.0);
        if let Some((_, src)) = reading {
            sh.lock().unwrap().source = src;
        }
        let cpu = sys.as_mut().map(|s| {
            s.refresh_cpu_usage();
            s.global_cpu_usage()
        }).unwrap_or(0.0);
        sh.lock().unwrap().samples.push(Sample { t: t0.elapsed().as_secs_f32(), temp, cpu });
        ctx.request_repaint();
        temp
    };

    set(&|s| s.phase = "Medindo a temperatura em repouso...".into());
    let mut idle = None;
    for _ in 0..3 {
        idle = sample(&sh).or(idle);
    }
    set(&|s| s.idle_temp = idle);

    // Phase 1: one core.
    set(&|s| s.phase = "Medindo o desempenho de 1 núcleo...".into());
    let ops = Arc::new(AtomicU64::new(0));
    let phase_stop = Arc::new(AtomicBool::new(false));
    let h = {
        let (o, p) = (ops.clone(), phase_stop.clone());
        std::thread::spawn(move || work(&p, &o))
    };
    let start = Instant::now();
    for _ in 0..SINGLE_SECS {
        if stop.load(Relaxed) {
            break;
        }
        sample(&sh);
    }
    phase_stop.store(true, Relaxed);
    let _ = h.join();
    let single = ops.load(Relaxed) as f64 / start.elapsed().as_secs_f64();
    set(&|s| s.single = Some(single));

    // Phase 2: every core for the chosen time.
    let ops = Arc::new(AtomicU64::new(0));
    let phase_stop = Arc::new(AtomicBool::new(false));
    let hs: Vec<_> = (0..threads)
        .map(|_| {
            let (o, p) = (ops.clone(), phase_stop.clone());
            std::thread::spawn(move || work(&p, &o))
        })
        .collect();
    let start = Instant::now();
    let mut last = 0;
    let mut note = String::new();
    while !stop.load(Relaxed) && start.elapsed() < Duration::from_secs(minutes * 60) {
        set(&|s| s.phase = format!("Estressando todos os {threads} núcleos..."));
        let temp = sample(&sh);
        let now = ops.load(Relaxed);
        let rate = (now - last) as f64;
        last = now;
        set(&|s| s.rates.push(rate));
        if temp.is_some_and(|t| t >= LIMIT_C) {
            note = format!("Teste interrompido por segurança: a temperatura passou de {LIMIT_C:.0} °C.");
            break;
        }
    }
    phase_stop.store(true, Relaxed);
    for h in hs {
        let _ = h.join();
    }
    let multi = ops.load(Relaxed) as f64 / start.elapsed().as_secs_f64();
    if stop.load(Relaxed) && note.is_empty() {
        note = "Teste cancelado.".into();
    }
    // A few seconds of cool-down so the chart shows the recovery.
    set(&|s| s.phase = "Resfriando...".into());
    for _ in 0..5 {
        sample(&sh);
    }
    set(&|s| {
        s.multi = Some(multi);
        s.note = note.clone();
        s.finished = true;
        s.phase = "Concluído".into();
    });
}

fn verdict_temp(t: f32) -> &'static str {
    match t {
        t if t < 70.0 => "Boa",
        t if t < 85.0 => "Normal",
        t if t < 95.0 => "Atenção",
        _ => "Ruim",
    }
}

/// Throttling: compares the first and last 20% of the per-second rates.
fn throttle_pct(rates: &[f64]) -> Option<f64> {
    let n = rates.len() / 5;
    if n < 2 {
        return None;
    }
    let avg = |r: &[f64]| r.iter().sum::<f64>() / r.len() as f64;
    let (a, b) = (avg(&rates[1..n + 1]), avg(&rates[rates.len() - n..]));
    (a > 0.0).then(|| (1.0 - b / a) * 100.0)
}

#[test]
fn throttle_detects_drop() {
    let r: Vec<f64> = (0..20).map(|i| if i < 10 { 100.0 } else { 70.0 }).collect();
    assert!((throttle_pct(&r).unwrap() - 30.0).abs() < 0.01);
    assert_eq!(throttle_pct(&[1.0; 5]), None);
}

impl Teste {
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let sh = self.shared.lock().unwrap();
        let samples = sh.samples.clone();
        let finished = sh.finished;
        let phase = sh.phase.clone();
        let rates = sh.rates.clone();
        let (single, multi, idle, note, source) = (sh.single, sh.multi, sh.idle_temp, sh.note.clone(), sh.source.clone());
        drop(sh);
        if finished {
            self.running = false;
        }

        use super::tema;
        let mut go = false;
        let mut halt = false;
        tema::page_header(ui, "Desempenho", "Estressa o processador, mede a pontuação e acompanha até quantos graus ele chega", |ui| {
            if self.running {
                halt = ui
                    .add(tema::danger("stop", "Parar"))
                    .clicked();
            } else {
                go = ui.add(if self.started.is_some() { tema::primary("rotate-right", "Testar novamente") } else { tema::primary("play", "Iniciar teste") }).clicked();
            }
            ui.add_enabled_ui(!self.running, |ui| {
                for m in [10, 3, 1] {
                    if tema::choice(ui, self.minutes == m, &format!("{m} min")) {
                        self.minutes = m;
                    }
                }
                ui.label(egui::RichText::new("Duração").color(tema::c().muted));
            });
        });
        if go {
            self.stop = Default::default();
            self.shared = Default::default();
            self.started = Some(Instant::now());
            self.running = true;
            let (m, st, s, c) = (self.minutes, self.stop.clone(), self.shared.clone(), ui.ctx().clone());
            std::thread::spawn(move || run(m, st, s, c));
        }
        if halt {
            self.stop.store(true, Relaxed);
        }

        if self.started.is_none() {
            tema::card_frame().inner_margin(32).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    tema::icon(ui, "flame", tema::c().accent_text, 64.0);
                    ui.add_space(14.0);
                    ui.label(egui::RichText::new("Teste de estresse do processador").size(20.0).family(tema::bold()));
                    ui.label(egui::RichText::new("Escolha a duração e clique em “Iniciar teste”. O computador vai ficar mais lento durante o teste.").color(tema::c().muted));
                    ui.add_space(16.0);
                    ui.horizontal_wrapped(|ui| {
                        for chip in ["Pontuação de 1 núcleo", "Pontuação de todos os núcleos", "Temperatura máxima", "Queda por calor", "Parada automática a 100 °C"] {
                            tema::chip(ui, chip);
                        }
                    });
                });
            });
            return;
        }
        let max_temp = samples.iter().filter_map(|s| s.temp).reduce(f32::max);
        let cur = samples.last().copied();
        egui::ScrollArea::vertical().id_salt("teste").show(ui, |ui| {
            // Progress strip
            tema::card_frame().inner_margin(14).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if self.running {
                        ui.add(egui::Spinner::new().color(tema::c().accent));
                    } else {
                        tema::inline(ui, "circle-check", tema::c().success);
                    }
                    ui.label(egui::RichText::new(&phase).family(tema::bold()));
                    let total = 3 + SINGLE_SECS + self.minutes * 60 + 5;
                    let el = if self.running { self.started.unwrap().elapsed().as_secs().min(total) } else { total };
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new(format!("{}:{:02}", el / 60, el % 60)).color(tema::c().muted));
                        ui.add(egui::ProgressBar::new(el as f32 / total as f32).desired_width(ui.available_width().min(380.0)).fill(tema::c().accent).corner_radius(6));
                    });
                });
                ui.add_space(12.0);
                let step = ["repouso", "1 núcleo", "Estressando", "Resfriando", "Concluído"].iter().rposition(|k| phase.contains(k)).unwrap_or(0);
                tema::stepper(ui, &["Repouso", "1 núcleo", "Todos os núcleos", "Resfriamento", "Concluído"], step);
            });
            ui.add_space(14.0);

            let w = (ui.available_width() - 14.0 * 3.0) / 4.0;
            let score = multi.or(single).map(|s| format!("{:.0}", s * 10.0)).unwrap_or("—".into());
            let score_sub = if multi.is_some() { "pontos · todos os núcleos" } else if single.is_some() { "pontos · 1 núcleo" } else { "medindo..." };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                let t = |o: Option<f32>| o.map(|t| format!("{t:.0} °C")).unwrap_or("—".into());
                tema::tile(ui, "thermometer", "Temperatura agora", &t(cur.and_then(|s| s.temp)), &source, w);
                tema::tile(ui, "flame", "Temperatura máxima", &t(max_temp), max_temp.map(verdict_temp).unwrap_or(""), w);
                tema::tile(ui, "cpu", "Uso do processador", &cur.map(|s| format!("{:.0}%", s.cpu)).unwrap_or("—".into()), "", w);
                tema::tile(ui, "trophy", "Pontuação", &score, score_sub, w);
            });
            ui.add_space(14.0);

            tema::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Temperatura e uso ao longo do teste").size(16.0).family(tema::bold()));
                });
                ui.add_space(8.0);
                chart(ui, &samples);
                if samples.len() > 3 && samples.iter().all(|s| s.temp.is_none()) {
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        tema::inline(ui, "triangle-warning", tema::c().warning);
                        ui.label(
                            egui::RichText::new("O Windows não informa a temperatura do processador sem um leitor de sensores. O desempenho é medido mesmo assim.")
                                .color(tema::c().warning),
                        );
                    });
                    #[cfg(windows)]
                    self.installer(ui);
                }
            });
            ui.add_space(14.0);
            self.results(ui, finished, single, multi, idle, max_temp, &source, &rates, note);
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn results(&mut self, ui: &mut egui::Ui, finished: bool, single: Option<f64>, multi: Option<f64>, idle: Option<f32>, max_temp: Option<f32>, source: &str, rates: &[f64], note: String) {
        if finished {
            ui.add_space(8.0);
            let mut i = vec![];
            if let Some(s) = single {
                i.push(kv("Pontuação 1 núcleo", format!("{:.0} pontos", s * 10.0)));
            }
            if let Some(m) = multi {
                i.push(kv("Pontuação todos os núcleos", format!("{:.0} pontos", m * 10.0)));
            }
            if let Some(t) = idle {
                i.push(kv("Temperatura em repouso", format!("{t:.0} °C")));
            }
            if let Some(t) = max_temp {
                i.push(kv("Temperatura máxima", format!("{t:.0} °C")));
                i.push(kv("Fonte da temperatura", source));
                i.push(kv("Situação", verdict_temp(t)));
            }
            if let Some(p) = throttle_pct(rates) {
                i.push(kv(
                    "Queda de desempenho por calor",
                    if p > 10.0 { format!("Atenção - caiu {p:.0}% durante o teste (provável superaquecimento)") } else { "Boa - desempenho estável".into() },
                ));
            }
            if !note.is_empty() {
                i.push(kv("Observação", note));
            }
            card(ui, &Section { t: "Resultado".into(), i }, 2000);
        }
    }
}

#[cfg(windows)]
impl Teste {
    /// Downloads the open-source LibreHardwareMonitor library (and PawnIO driver) used to read the CPU sensor.
    fn installer(&mut self, ui: &mut egui::Ui) {
        if let Some(m) = self.install_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.install_msg = m;
            self.install_rx = None;
        }
        ui.horizontal_wrapped(|ui| {
            let busy = self.install_rx.is_some();
            if ui.add_enabled(!busy && !self.running, super::tema::secondary("download", "Instalar leitor de temperatura")).clicked() {
                let (tx, rx) = std::sync::mpsc::channel();
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let out = super::run_ps(include_str!("instalar_sensor.ps1")).unwrap_or_default();
                    let msg = out.lines().rev().find(|l| l.contains('|')).map(|l| l.split_once('|').unwrap().1.trim().to_string());
                    let _ = tx.send(msg.unwrap_or("Não foi possível instalar o leitor (sem resposta).".into()));
                    ctx.request_repaint();
                });
                self.install_rx = Some(rx);
            }
            if busy {
                ui.spinner();
                ui.label("Baixando o leitor de sensores (LibreHardwareMonitor, gratuito)...");
            } else if self.install_msg.is_empty() {
                ui.label(egui::RichText::new("Baixa da internet um leitor gratuito de sensores (precisa de internet, uma única vez).").weak());
            } else {
                ui.label(&self.install_msg);
            }
        });
    }
}

/// Temperature (red, 20-110 °C) and CPU use (blue, 0-100%) over time.
fn chart(ui: &mut egui::Ui, s: &[Sample]) {
    use super::tema;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 240.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 10.0, tema::c().surface2);
    let tmax = s.last().map(|x| x.t).unwrap_or(1.0).max(10.0);
    let x = |t: f32| rect.left() + 8.0 + (rect.width() - 16.0) * t / tmax;
    let y = |v: f32| rect.bottom() - 8.0 - (rect.height() - 16.0) * v.clamp(0.0, 1.0);
    for c in [40.0, 60.0, 80.0, 100.0] {
        let yy = y((c - 20.0) / 90.0);
        p.hline(rect.x_range(), yy, egui::Stroke::new(1.0, tema::c().border.gamma_multiply(0.7)));
        p.text(egui::pos2(rect.left() + 6.0, yy - 2.0), egui::Align2::LEFT_BOTTOM, format!("{c:.0} °C"), egui::FontId::proportional(11.0), tema::c().muted);
    }
    let cpu: Vec<_> = s.iter().map(|q| egui::pos2(x(q.t), y(q.cpu / 100.0))).collect();
    p.add(egui::Shape::line(cpu, egui::Stroke::new(2.0, tema::c().accent.gamma_multiply(0.8))));
    let temp: Vec<_> = s.iter().filter_map(|q| q.temp.map(|t| egui::pos2(x(q.t), y((t - 20.0) / 90.0)))).collect();
    // Soft glow under the temperature line.
    for w in temp.windows(2) {
        let (a, b) = (w[0], w[1]);
        let base = rect.bottom() - 8.0;
        p.add(egui::Shape::convex_polygon(vec![a, b, egui::pos2(b.x, base), egui::pos2(a.x, base)], tema::c().danger.gamma_multiply(0.10), egui::Stroke::NONE));
    }
    p.add(egui::Shape::line(temp, egui::Stroke::new(2.5, tema::c().danger)));
    let f = egui::FontId::proportional(12.0);
    p.text(rect.right_top() + egui::vec2(-12.0, 10.0), egui::Align2::RIGHT_TOP, "● uso do processador", f.clone(), tema::c().accent);
    p.text(rect.right_top() + egui::vec2(-170.0, 10.0), egui::Align2::RIGHT_TOP, "● temperatura", f, tema::c().danger);
}

/// PowerShell's `-match`, only for what the installer's filters use: literals, `\.`, `\d`, `[a-z]`, `?` and `|`.
#[cfg(test)]
fn ps_match(name: &str, pattern: &str) -> bool {
    fn here(s: &[u8], p: &[u8]) -> bool {
        let one = |ok: fn(u8, &[u8]) -> bool, len: usize| {
            let hit = s.first().is_some_and(|c| ok(c.to_ascii_lowercase(), p));
            let optional = p.get(len) == Some(&b'?');
            hit && here(&s[1..], &p[len + optional as usize..]) || optional && here(s, &p[len + 1..])
        };
        match p {
            [] => true,
            [b'\\', b'd', ..] => one(|c, _| c.is_ascii_digit(), 2),
            [b'\\', b'.', ..] => one(|c, _| c == b'.', 2),
            [b'[', _, b'-', _, b']', ..] => one(|c, p| (p[1]..=p[3]).contains(&c), 5),
            [c, ..] => {
                assert!(c.is_ascii_alphanumeric(), "the test can't read this filter");
                one(|c, p| c == p[0], 1)
            }
        }
    }
    pattern.split('|').any(|p| (0..=name.len()).any(|i| here(&name.as_bytes()[i..], p.as_bytes())))
}

/// Regression: the installer took the .NET 10 package, which Windows PowerShell can't load, and said "instalado".
#[test]
fn installer_takes_the_net_framework_package() {
    let s = include_str!("instalar_sensor.ps1");
    let filter = |op: &str| s.split_once(&format!("$_.name {op} '")).unwrap().1.split_once('\'').unwrap().0;
    let (framework, modern) = (filter("-match"), filter("-notmatch"));
    let pick = |names: &[&'static str]| names.iter().find(|n| ps_match(n, framework)).or(names.iter().find(|n| !ps_match(n, modern))).copied();
    // Release v0.9.6, in the order GitHub lists it.
    assert_eq!(pick(&["LibreHardwareMonitor.NET.10.zip", "LibreHardwareMonitor.zip"]), Some("LibreHardwareMonitor.zip"));
    // Other ways of naming the same two.
    assert_eq!(pick(&["LibreHardwareMonitor.zip", "LibreHardwareMonitor-net472.zip"]), Some("LibreHardwareMonitor-net472.zip"));
    assert_eq!(pick(&["LibreHardwareMonitor-net10.0.zip", "LibreHardwareMonitor.NET.4.7.2.zip"]), Some("LibreHardwareMonitor.NET.4.7.2.zip"));
    // Nothing fits: an error, never the first one that shows up.
    assert_eq!(pick(&["LibreHardwareMonitor.NET.10.zip", "LibreHardwareMonitor-net8.0.zip", "LibreHardwareMonitor.NET.9.zip"]), None);
    assert_eq!(s.matches("$asset = ").count(), 2);
    assert!(s.contains("if (-not $asset) { throw "));
}

/// The program only says "instalado" after loading the library where it was installed, as the reader does.
#[test]
fn installer_says_ok_only_after_loading() {
    let mut rest = include_str!("instalar_sensor.ps1");
    // In this order: unpack, put the old version aside, copy, resolve dependencies, load, open, answer.
    for step in ["Expand-Archive ", "Move-Item -Path $dest -Destination $velho", "Copy-Item ", "add_AssemblyResolve(", "::LoadFrom($dll)", "New-Object LibreHardwareMonitor.Hardware.Computer", ".Open()", "\"OK|", "\"ERRO|"] {
        rest = rest.split_once(step).unwrap_or_else(|| panic!("fora do lugar: {step}")).1;
    }
    let reader = include_str!("temperatura.ps1");
    assert!(reader.find("add_AssemblyResolve(").unwrap() < reader.find("::LoadFrom($dll)").unwrap());
}
